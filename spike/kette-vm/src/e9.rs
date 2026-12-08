//! E9 — the review's proposal: a newtype around `Handle` that is `Send`. The
//! child sends its handle to the parent over a Rust channel and keeps its
//! scope open until the parent has rooted a copy and acknowledged.
use std::sync::mpsc;

use vm::{Handle, JSRuntime, Object};

use crate::{R, eval_i64, expect, lookup, new_vm};

/// An object handle on its way to another thread.
struct ToParent(Handle<'static, Object>);

// SAFETY: a handle is a slot in the sending thread's handle block, and it is a
// valid root exactly while that block's scope is open and the sending thread's
// state is registered with the VM. The sender keeps both true until the
// receiver has acknowledged, which the handshake below guarantees. The
// receiver reads the slot only while it is an attached, running mutator — no
// collection can run then — and roots a copy in its own scope before it
// acknowledges.
unsafe impl Send for ToParent {}

/// Drop the scope borrow from a handle; `ToParent` states what must hold.
fn to_parent(h: Handle<'_, Object>) -> Handle<'static, Object> {
    // SAFETY: `Handle<'a, Object>` and `Handle<'static, Object>` have the same
    // layout; the lifetime only borrows the scope, and `ToParent` documents
    // how the scope is kept alive instead.
    unsafe { std::mem::transmute(h) }
}

pub fn e9() -> R {
    let vm = new_vm();
    let rt = vm.runtime_id::<JSRuntime>();
    let (sent_tx, sent_rx) = mpsc::channel::<ToParent>();
    let (ack_tx, ack_rx) = mpsc::channel::<()>();
    let (gc_tx, gc_rx) = mpsc::channel::<()>();
    let (gc_done_tx, gc_done_rx) = mpsc::channel::<()>();

    let gc_vm = vm.clone();
    let gc = std::thread::spawn(move || {
        let mut g = gc_vm.attach();
        let mut collections = 0;
        while g.heap().enter_syscall(|| gc_rx.recv()).is_ok() {
            g.heap().collect();
            collections += 1;
            gc_done_tx.send(()).expect("gc ack");
        }
        collections
    });

    let child_vm = vm.clone();
    let child = std::thread::spawn(move || -> R {
        let mut c = child_vm.attach();
        c.handle_scope(|c, scope| -> R {
            eval_i64(c, "globalThis.makeResult = function () { return { answer: 42, items: [1, 2, 3] }; }; 1")?;
            eval_i64(c, "globalThis.result = makeResult(); 1")?;
            let result: Handle<Object> = lookup(c, &scope, "result")?;
            sent_tx.send(ToParent(to_parent(result))).map_err(|_| "parent gone")?;
            // the scope stays open, the handle a root, until the parent is done
            c.heap().enter_syscall(|| ack_rx.recv().map_err(|_| "no ack".to_string()))?;
            Ok(())
        })
    });

    let mut parent = vm.attach();
    let mut outcome = Err("not run".to_string());
    parent.handle_scope(|p, scope| -> R {
        eval_i64(p, "globalThis.parent = { children: {} }; 1")?;
        let state = lookup(p, &scope, "parent")?;
        eval_i64(
            p,
            "globalThis.store = function (s, id, r) { s.children[id] = r; return 1; }; 1",
        )?;
        let store = lookup(p, &scope, "store")?;

        let received = p
            .heap()
            .enter_syscall(|| sent_rx.recv().map_err(|_| "nothing arrived".to_string()))?;
        // a full collection runs while the handle sits in this thread, unread
        gc_tx.send(()).map_err(|_| "gc thread gone")?;
        p.heap()
            .enter_syscall(|| gc_done_rx.recv().map_err(|_| "gc thread gone".to_string()))?;

        // read the slot and root a copy here
        let copy: Handle<Object> = scope.handle(received.0.as_tagged(p.heap()));
        let undefined = {
            let heap = p.heap();
            heap.known().undefined.get(heap).raw()
        };
        let id = {
            let text = p.intern(&scope, "1.1");
            let heap = p.heap();
            text.as_tagged(heap).erase().raw()
        };
        p.execute(store, &[undefined, state.raw(), id, copy.raw()], rt)
            .map_err(|e| format!("thrown: {e:?}"))?;
        ack_tx.send(()).map_err(|_| "child gone")?;
        outcome = Ok(());
        Ok(())
    })?;
    outcome?;
    child.join().map_err(|_| "child panicked")??;
    drop(gc_tx);
    gc.join().map_err(|_| "gc thread panicked")?;

    // the child's thread and its scope are gone; the parent's copy is its own root
    parent.heap().collect();
    let answer = eval_i64(&mut parent, "parent.children['1.1'].answer")?;
    expect(
        answer,
        42,
        "the parent holds the child's object, by reference",
    )?;
    let items = eval_i64(&mut parent, "parent.children['1.1'].items[2]")?;
    expect(
        items,
        3,
        "its content survived the child's exit and a collection",
    )
}
