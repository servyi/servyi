//! E10 — a host function the script calls, with a string in and a string out.
//! A native is a plain function pointer, so its state lives in a runtime's
//! per-VM state, fetched back through `HostCtx::runtime`.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vm::{
    Args, CallInfo, DenseString, EdgeVisitable, HostCtx, JSRuntime, Object, PropertyDescriptor,
    Runtime, RuntimeId, SetupError, Tagged, VM, Value, Visitor,
};

use crate::{R, eval_i64, expect};

/// The host's per-VM state. It holds no heap references, so there is nothing
/// to visit.
#[derive(Default)]
struct HostState {
    calls: Arc<AtomicUsize>,
}

impl Runtime for HostState {
    const ID: RuntimeId = RuntimeId(3);

    fn setup(vm: &mut VM, state: &mut Self) -> Result<(), SetupError> {
        state.calls = Arc::new(AtomicUsize::new(0));
        let echo = vm.register_native(host_echo);
        let mut thread = vm.attach();
        thread.handle_scope(|thread, scope| {
            let text = thread.intern(&scope, "hostEcho");
            let heap = thread.heap();
            let name = scope.handle(text.as_tagged(heap).erase().as_name());
            let function = Object::native_function(heap, &scope, echo, 1);
            let global = vm.known().global_object.get_handle(heap, &scope);
            Object::define_own_property_ordinary(
                heap,
                &scope,
                global,
                name,
                PropertyDescriptor::method(function.erase()),
            )
            .expect("define hostEcho");
        });
        Ok(())
    }
}

impl EdgeVisitable for HostState {
    fn visit_edges(&self, _visitor: &mut dyn Visitor) {}
}

/// `hostEcho(x)`: `"echo:" + x + "#" + call number`, the number kept in the
/// host state.
fn host_echo<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<HostState>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let arg = args.get_handle(heap, 0);
        let text = arg
            .as_tagged(heap)
            .get_as::<DenseString>(heap)
            .map(|s| s.to_rust_string(heap))
            .unwrap_or_default();
        let count = host.calls.fetch_add(1, Ordering::SeqCst);
        vm.interner()
            .intern_str(heap, &scope, &format!("echo:{text}#{count}"))
            .as_tagged(heap)
            .erase()
    })
}

pub fn e10() -> R {
    let vm = VM::new::<mark_sweep::MarkSweep, vm::DefaultInterpreter>(
        mark_sweep::MarkSweepConfig::default(),
    )
    .expect("create heap")
    .add::<vm::VmCore>()
    .expect("install the VM core")
    .add::<JSRuntime>()
    .expect("install the JS runtime")
    .add::<HostState>()
    .expect("install the host runtime");
    vm.arm_gc_stress();

    let mut t = vm.attach();
    let calls = vm.runtime::<HostState>().calls.clone();
    let first = eval_i64(
        &mut t,
        "hostEcho('a') === 'echo:a#0' && hostEcho('bcd') === 'echo:bcd#1' ? 1 : 0",
    )?;
    expect(
        first,
        1,
        "two calls returned the strings the host built, in call order",
    )?;
    expect(
        calls.load(Ordering::SeqCst) as i64,
        2,
        "the host state counted the calls",
    )
}
