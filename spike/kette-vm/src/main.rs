//! KetteVM spike: does what the design assumes about the engine hold?
//!
//!   kette-spike all   E1..E5, the positive experiments
//!   kette-spike e6    the negative one (expected to hang; a watchdog reports it)
//!
//! Every experiment prints one line, `[En] PASS: ...` or `[En] FAIL: ...`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use mark_sweep::{MarkSweep, MarkSweepConfig};
use vm::{DefaultInterpreter, Handle, JSRuntime, JavascriptCompiler, Object, Thread, VM, VmCore};

type R = Result<(), String>;

fn new_vm() -> VM {
    let vm = VM::new::<MarkSweep, DefaultInterpreter>(MarkSweepConfig::default())
        .expect("create heap")
        .add::<VmCore>()
        .expect("install the VM core")
        .add::<JSRuntime>()
        .expect("install the JS runtime");
    // collect on every allocation in a `--features vm/stress-minor-gc` build; a
    // no-op otherwise
    vm.arm_gc_stress();
    vm
}

fn eval_i64(thread: &mut Thread, src: &str) -> Result<i64, String> {
    let v = thread
        .eval::<JavascriptCompiler>(src)
        .map_err(|e| e.to_string())?;
    v.to_i64()
        .ok_or_else(|| format!("not a small integer: {v:?}"))
}

/// The object a script left under the global `name`, rooted for the host.
///
/// The host never reads the value word that `eval` or `execute` returns as
/// a pointer: the engine guarantees that word only under the heap borrow it
/// was loaded under (`vm_core/src/value.rs`). A property read — the
/// engine's `[[Get]]` — hands back a value anchored to that borrow, which
/// is rooted at once, as the engine's own call sites do.
fn lookup<'s>(
    t: &mut Thread,
    scope: &'s vm::HandleScope<'_>,
    name: &str,
) -> Result<Handle<'s, Object>, String> {
    let (vm, heap, state) = t.split();
    let global = vm.known().global_object.get_handle(heap, &scope);
    let key = vm.interner().intern_str(heap, &scope, name);
    let value = Object::get_property(
        vm,
        heap,
        state,
        global.erase(),
        global.erase(),
        key.erase(),
        false,
    )
    .map_err(|_| format!("reading the global `{name}` threw"))?;
    let rooted = scope.handle(value);
    scope
        .cast(heap, rooted.as_tagged(heap))
        .ok_or_else(|| format!("the global `{name}` is not an object"))
}

/// Call `f` with the state the host holds; the script's return value as a
/// small integer. The argument window a host hands to `execute` starts with
/// the receiver, as the engine's own call sites do; then come the parameters.
fn call(
    t: &mut Thread,
    f: Handle<Object>,
    state: Handle<Object>,
    rt: vm::RuntimeId,
) -> Result<i64, String> {
    // the window starts with the receiver: `f(state)` is [this, state]
    let heap = t.heap();
    let undefined = heap.known().undefined.get(heap).raw();
    t.execute(f, &[undefined, state.raw()], rt)
        .map_err(|e| format!("thrown: {e:?}"))?
        .to_i64()
        .ok_or_else(|| "not a small integer".to_string())
}

fn expect(v: i64, want: i64, what: &str) -> R {
    if v == want {
        Ok(())
    } else {
        Err(format!("{what}: got {v}, wanted {want}"))
    }
}

/// E1 — two OS threads, one heap: an object one thread created is read and
/// changed by the other, and the first thread sees the change.
fn e1() -> R {
    let vm = new_vm();
    let mut a = vm.attach();
    eval_i64(&mut a, "globalThis.shared = { n: 1, obj: { x: 42 } }; 1")?;

    let vm_b = vm.clone();
    let b = std::thread::spawn(move || {
        let mut b = vm_b.attach();
        let saw = eval_i64(&mut b, "shared.obj.x")?;
        eval_i64(&mut b, "shared.obj.x = 43; shared.n += 1; 1")?;
        Ok::<_, String>(saw)
    });
    // thread a is attached and waits in host code: it must not hold up the GC
    let saw = a
        .heap()
        .enter_syscall(|| b.join().map_err(|_| "thread b panicked".to_string()))??;

    expect(saw, 42, "thread b read the object thread a made")?;
    let back = eval_i64(&mut a, "shared.obj.x * 100 + shared.n")?;
    expect(back, 4302, "thread a read back the change thread b made")
}

const HELPERS: &str = r#"
globalThis.makeState = function (n) { return { next_transition: "step", n: n }; };
globalThis.step = function (s) { s.n = s.n + 1; return 1; };
globalThis.getN = function (s) { return s.n; };
1
"#;

/// E2 — the host holds a state as a handle. Between transitions, other
/// threads force full collections while this thread is in `enter_syscall`;
/// the state is stepped and read back through the same handle each time.
fn e2() -> R {
    let vm = new_vm();
    let rt = vm.runtime_id::<JSRuntime>();
    let (ask, asked) = mpsc::channel::<()>();
    let (done, done_rx) = mpsc::channel::<u32>();
    let gc_vm = vm.clone();
    let gc = std::thread::spawn(move || {
        let mut g = gc_vm.attach();
        let mut collections = 0;
        // attached and waiting in host code: must be inside enter_syscall
        while g.heap().enter_syscall(|| asked.recv()).is_ok() {
            g.heap().collect();
            g.heap().collect_minor();
            collections += 1;
            done.send(collections).expect("ack");
        }
    });

    let mut t = vm.attach();
    let mut values = Vec::new();
    let mut collections_seen = 0;
    t.handle_scope(|t, scope| -> R {
        eval_i64(t, HELPERS)?;
        eval_i64(t, "globalThis.state = makeState(7); 1")?;
        let state = lookup(t, &scope, "state")?;
        let step = lookup(t, &scope, "step")?;
        let get = lookup(t, &scope, "getN")?;

        values.push(call(t, get, state, rt)?);
        for _ in 0..5 {
            // one transition: the host hands ITS handle to the script
            call(t, step, state, rt)?;
            // host phase: a full collection elsewhere, waited for from
            // inside enter_syscall
            ask.send(()).map_err(|_| "gc thread gone")?;
            collections_seen = t
                .heap()
                .enter_syscall(|| done_rx.recv().map_err(|_| "gc thread gone".to_string()))?;
            // the next transition reads the state through the same host handle
            values.push(call(t, get, state, rt)?);
        }
        Ok(())
    })?;
    drop(ask);
    gc.join().map_err(|_| "gc thread panicked")?;

    if values == [7, 8, 9, 10, 11, 12] && collections_seen == 5 {
        Ok(())
    } else {
        Err(format!(
            "state read back {values:?} after {collections_seen} collections"
        ))
    }
}

/// E3 — a child hands its result to the parent by reference: the object
/// stays in the shared heap, a rooted container keeps it, and only the id
/// crosses the Rust channel.
fn e3() -> R {
    let vm = new_vm();
    let mut parent = vm.attach();
    eval_i64(
        &mut parent,
        "globalThis.RESULTS = {}; globalThis.parent = { children: {} }; 1",
    )?;

    let (ids, id_rx) = mpsc::channel::<String>();
    let child_vm = vm.clone();
    let child = std::thread::spawn(move || -> R {
        let mut c = child_vm.attach();
        for i in 0..50 {
            eval_i64(
                &mut c,
                &format!("globalThis.garbage = [{{ i: {i} }}, {{ i: {i} }}]; 1"),
            )?;
        }
        eval_i64(
            &mut c,
            "globalThis.RESULTS['1.1'] = { answer: 42, items: [1, 2, 3] }; 1",
        )?;
        ids.send("1.1".to_string()).map_err(|_| "parent gone")?;
        Ok(())
    });
    parent
        .heap()
        .enter_syscall(|| child.join().map_err(|_| "child panicked".to_string()))??;
    let id = id_rx.recv().map_err(|_| "no id arrived")?;

    // the child's thread is gone, and a full collection runs before the parent
    // looks at the result
    parent.heap().collect();
    eval_i64(
        &mut parent,
        &format!("parent.children['{id}'] = RESULTS['{id}']; delete RESULTS['{id}']; 1"),
    )?;
    parent.heap().collect();
    parent.heap().collect_minor();

    // it is the child's object itself, not a copy: two names, one object
    let same = eval_i64(
        &mut parent,
        "parent.a = parent.children['1.1']; parent.a.answer = 43; parent.children['1.1'].answer",
    )?;
    expect(
        same,
        43,
        "the parent holds a reference to the child's object",
    )?;
    let item = eval_i64(&mut parent, "parent.children['1.1'].items[2]")?;
    expect(item, 3, "the result's content survived two collections")
}

/// E4 — the store/restore round trip on an object that does not survive it,
/// the mismatch report in the design's format, and the repair.
fn e4() -> R {
    let mut t = new_vm().attach();
    eval_i64(
        &mut t,
        r#"
globalThis.show = function (v) {
    if (v === undefined) return "undefined";
    if (typeof v === "function") return "<function>";
    if (typeof v === "number" && isNaN(v)) return "NaN";
    return JSON.stringify(v);
};
globalThis.firstDiff = function (a, b, path) {
    if (a === b) return null;
    if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) {
        return path + ": in original object " + show(a) + " in restored object " + show(b);
    }
    if (Array.isArray(a)) {
        for (var i = 0; i < a.length; i++) {
            var d = firstDiff(a[i], b[i], path + "[" + i + "]");
            if (d !== null) return d;
        }
        return a.length === b.length ? null : path + ": in original object length " + a.length + " in restored object length " + b.length;
    }
    for (var k in a) {
        var p = path + "." + k;
        if (!(k in b)) return p + ": in original object " + show(a[k]) + " in restored object <missing>";
        var d = firstDiff(a[k], b[k], p);
        if (d !== null) return d;
    }
    for (var k2 in b) {
        if (!(k2 in a)) return path + "." + k2 + ": in original object <missing> in restored object " + show(b[k2]);
    }
    return null;
};
globalThis.report = "";
1"#,
    )?;
    let report = eval_i64(
        &mut t,
        r#"
var s = { next_transition: "a", f: function () {}, items: [1, undefined, 3], tmp: NaN };
var r = JSON.parse(JSON.stringify(s));
report = firstDiff(s, r, "");
report === ".f: in original object <function> in restored object <missing>" ? 1 : 0
"#,
    )?;
    expect(
        report,
        1,
        "the first mismatch is reported in the design's format",
    )?;
    let all = eval_i64(
        &mut t,
        r#"
var s = { next_transition: "a", f: function () {}, items: [1, undefined, 3], tmp: NaN };
var out = [];
var r = JSON.parse(JSON.stringify(s));
var ks = ["f", "items", "tmp"];
for (var i = 0; i < ks.length; i++) { var d = firstDiff(s[ks[i]], r[ks[i]], "." + ks[i]); if (d !== null) out.push(d); }
out.push(firstDiff(s.items[1], r.items[1], ".items[1]"));
print(out.join("\n"));
1
"#,
    )?;
    expect(all, 1, "every mismatch listed")?;
    // the repair: plain data only; then the round trip is the identity
    let repaired = eval_i64(
        &mut t,
        "var s = { next_transition: \"a\", items: [1, null, 3], tmp: null }; firstDiff(s, JSON.parse(JSON.stringify(s)), \"\") === null ? 1 : 0",
    )?;
    expect(repaired, 1, "a repaired state round-trips unchanged")
}

/// E5 — the code is replaced while a thread waits at a safepoint. A
/// function handle the host took before the swap, and a fresh lookup after.
fn e5() -> R {
    let vm = new_vm();
    let rt = vm.runtime_id::<JSRuntime>();
    let (parked_tx, parked_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (seen_tx, seen_rx) = mpsc::channel::<(Option<i64>, Option<i64>)>();
    let w_vm = vm.clone();
    let worker = std::thread::spawn(move || -> R {
        let mut t = w_vm.attach();
        t.handle_scope(|t, scope| -> R {
            eval_i64(t, HELPERS)?;
            eval_i64(t, "globalThis.state = makeState(0); 1")?;
            let state = lookup(t, &scope, "state")?;
            let before = lookup(t, &scope, "step")?;

            parked_tx.send(()).map_err(|_| "main gone")?;
            t.heap()
                .enter_syscall(|| go_rx.recv().map_err(|_| "main gone".to_string()))?;

            // the handle taken before the swap
            let old = call(t, before, state, rt)?;
            // a fresh lookup after it
            let fresh = lookup(t, &scope, "step")?;
            let new = call(t, fresh, state, rt)?;
            seen_tx
                .send((Some(old), Some(new)))
                .map_err(|_| "main gone")?;
            Ok(())
        })
    });

    let mut main = vm.attach();
    main.heap()
        .enter_syscall(|| parked_rx.recv().map_err(|_| "worker gone".to_string()))?;
    // the worker is at a safepoint: replace the code
    eval_i64(
        &mut main,
        "globalThis.step = function (s) { s.n = s.n + 100; return 2; }; 1",
    )?;
    // and source that does not compile is an error, not a crash
    let err = main
        .eval::<JavascriptCompiler>("globalThis.step = function (s) {")
        .err()
        .map(|e| e.to_string());
    go_tx.send(()).map_err(|_| "worker gone")?;
    main.heap()
        .enter_syscall(|| worker.join().map_err(|_| "worker panicked".to_string()))??;
    let (old, new) = seen_rx.recv().map_err(|_| "no result")?;
    println!(
        "[E5] after the swap: the old handle returned {old:?}, a fresh lookup returned {new:?}"
    );
    expect(new.unwrap_or(0), 2, "a fresh lookup runs the new code")?;
    match err {
        Some(text) if !text.is_empty() => Ok(()),
        _ => Err("a syntax error was not reported".into()),
    }
}

mod e10;
mod e11;
mod e7;
mod e9;

use e7::e7;
use e9::e9;
use e10::e10;
use e11::e11;

fn main() {
    let which = std::env::args().nth(1).unwrap_or_else(|| ALL.into());
    match which.as_str() {
        "e6" => {
            stall("E6", "an explicit collection", collect_once);
            return;
        }
        "e8" => {
            stall("E8", "allocation alone", allocate);
            return;
        }
        // e11 reports and exits on its own
        other if other.starts_with("e11") => {
            e11(other);
            return;
        }
        _ => {}
    }
    let runs: [(&str, fn() -> R); RUN_COUNT] = [
        ("E1", e1),
        ("E2", e2),
        ("E3", e3),
        ("E4", e4),
        ("E5", e5),
        ("E7", e7),
        ("E9", e9),
        ("E10", e10),
    ];
    let picked: Vec<_> = runs
        .into_iter()
        .filter(|(name, _)| which == ALL || name.eq_ignore_ascii_case(&which))
        .collect();
    // an unknown name is an error, never a silent success
    if picked.is_empty() {
        eprintln!("unknown experiment `{which}`: `{ALL}`, e1..e5, e6, e7, e8, e9, e10, or e11…");
        std::process::exit(2);
    }
    let mut failed = 0;
    for (name, f) in picked {
        match f() {
            Ok(()) => println!("[{name}] PASS"),
            Err(e) => {
                failed += 1;
                println!("[{name}] FAIL: {e}");
            }
        }
    }
    if failed == 0 {
        println!("ALL PASS");
    } else {
        println!("{failed} FAILED");
    }
    std::process::exit(if failed == 0 { 0 } else { 1 });
}

/// The selector that runs every positive experiment.
const ALL: &str = "all";
/// How many positive experiments there are.
const RUN_COUNT: usize = 8;

/// The stall experiment. An attached thread is idle in host code outside
/// `enter_syscall`; the main thread, also attached, does `work`.
fn stall(name: &'static str, what: &'static str, work: fn(&mut Thread) -> R) {
    let vm = new_vm();
    let idle_vm = vm.clone();
    std::thread::spawn(move || {
        let idle = idle_vm.attach();
        std::thread::sleep(Duration::from_secs(60));
        drop(idle);
    });
    std::thread::sleep(Duration::from_millis(200));
    let mut main = vm.attach();
    let started = Instant::now();
    let watchdog = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(8));
        println!(
            "[{name}] OBSERVED: {what} did not complete within 8 s while an attached thread was idle outside enter_syscall"
        );
        std::process::exit(99);
    });
    match work(&mut main) {
        Ok(()) => println!("[{name}] {what} completed in {:?}", started.elapsed()),
        Err(e) => println!("[{name}] {what} failed: {e}"),
    }
    drop(watchdog);
}

fn collect_once(t: &mut Thread) -> R {
    t.heap().collect();
    Ok(())
}

fn allocate(t: &mut Thread) -> R {
    eval_i64(
        t,
        "var a = []; for (var i = 0; i < 20000; i++) a.push({ x: i }); 1",
    )?;
    Ok(())
}
