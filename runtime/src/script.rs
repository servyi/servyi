//! Reading a value out of the script, and calling into it (`docs/design.md`,
//! 2.3; M12).
//!
//! What `eval` and `execute` return is a bare value word, which the engine
//! guarantees only under the heap borrow it was loaded under
//! (`vm_core/src/value.rs`). So the host never reads a pointer through one.
//! A value leaves the script by name: the host reads a property — the
//! engine's `[[Get]]`, anchored to that borrow (`vm_core/src/access.rs`) —
//! and roots the result at once, as the engine's own call sites do. The word
//! a call returns is left alone.

use bytecode::Program;
use vm::{Handle, HandleScope, JSRuntime, JavascriptCompiler, Object, Tagged, Thread, Value};

/// What stopped the host: the script's own words where it has any.
pub type Fault = String;

const THROWN: &str = "the script threw";
const EXCEPTION_MESSAGE_PROPERTY: &str = "message";

/// Run `source` as a script.
pub fn eval(thread: &mut Thread, source: &str) -> Result<(), Fault> {
    thread
        .eval::<JavascriptCompiler>(source)
        .map(|_word| ())
        .map_err(|e| match take_exception(thread) {
            Some(exception) => format!("{e}: {exception}"),
            None => e.to_string(),
        })
}

/// The Rust text of a script string, whichever of the engine's three string
/// representations it is (`vm_core/src/objects/string.rs`).
pub fn text(heap: &vm::Heap, value: Tagged<'_, Value>) -> Option<String> {
    vm::StringRef::try_from(heap, value).map(|string| string.to_rust_string(heap))
}

/// The global object.
fn global_object<'s>(
    thread: &mut Thread,
    scope: &'s HandleScope<'_>,
) -> Result<Handle<'s, Object>, Fault> {
    let (vm, heap, _state) = thread.split();
    Ok(vm.known().global_object.get_handle(heap, scope))
}

/// The property `name` of `holder`, rooted.
fn property<'s>(
    thread: &mut Thread,
    scope: &'s HandleScope<'_>,
    holder: Handle<'s, Object>,
    name: &str,
) -> Result<Handle<'s, Value>, Fault> {
    let (vm, heap, state) = thread.split();
    let key = vm.interner().intern_str(heap, scope, name);
    let value = Object::get_property(
        vm,
        heap,
        state,
        holder.erase(),
        holder.erase(),
        key.erase(),
        false,
    )
    .map_err(|_| THROWN.to_string())?;
    // rooted at once: the heap is free again, and the value survives what comes next
    Ok(scope.handle(value))
}

/// The global `name` as an object. `None` when there is no such global, or
/// it is not an object.
pub fn object<'s>(
    thread: &mut Thread,
    scope: &'s HandleScope<'_>,
    name: &str,
) -> Result<Option<Handle<'s, Object>>, Fault> {
    let global = global_object(thread, scope)?;
    let value = property(thread, scope, global, name)?;
    let heap = thread.heap();
    Ok(scope.cast(heap, value.as_tagged(heap)))
}

/// The text of the global `name`. `None` when there is no such global, or it
/// is not a string.
pub fn text_of_global(
    thread: &mut Thread,
    scope: &HandleScope<'_>,
    name: &str,
) -> Result<Option<String>, Fault> {
    let global = global_object(thread, scope)?;
    let value = property(thread, scope, global, name)?;
    let heap = thread.heap();
    Ok(text(heap, value.as_tagged(heap)))
}

/// The text of the property `name` of `holder`. `None` when there is no such
/// property, or it is not a string.
pub fn text_of(
    thread: &mut Thread,
    scope: &HandleScope<'_>,
    holder: Handle<'_, Object>,
    name: &str,
) -> Result<Option<String>, Fault> {
    let value = property(thread, scope, holder, name)?;
    let heap = thread.heap();
    Ok(text(heap, value.as_tagged(heap)))
}

/// The property `name` of `holder` as an object, rooted. `None` when there
/// is no such property, or it is not an object.
pub fn object_of<'s>(
    thread: &mut Thread,
    scope: &'s HandleScope<'_>,
    holder: Handle<'s, Object>,
    name: &str,
) -> Result<Option<Handle<'s, Object>>, Fault> {
    let value = property(thread, scope, holder, name)?;
    let heap = thread.heap();
    Ok(scope.cast(heap, value.as_tagged(heap)))
}

/// Call `function`. The window a host hands to `execute` starts with the
/// receiver; the `arguments` follow it (M8).
pub fn call(
    thread: &mut Thread,
    function: Handle<'_, Object>,
    arguments: &[Handle<'_, Object>],
) -> Result<(), Fault> {
    let runtime = thread.vm().runtime_id::<JSRuntime>();
    let heap = thread.heap();
    let undefined = heap.known().undefined.get(heap).raw();
    let mut window = vec![undefined];
    for argument in arguments {
        window.push(argument.raw());
    }
    thread
        .execute(function, &window, runtime)
        .map(|_word| ())
        .map_err(|_| match take_exception(thread) {
            Some(exception) => format!("{THROWN}: {exception}"),
            None => THROWN.to_string(),
        })
}

/// Run a program compiled without running (M5): the swap of `recompile`
/// (2.7).
pub fn run_program(thread: &mut Thread, program: Program) -> Result<(), Fault> {
    let runtime = thread.vm().runtime_id::<JSRuntime>();
    thread
        .run_program(program, runtime)
        .map(|_word| ())
        .map_err(|e| e.to_string())
}

/// The exception the script threw and nothing caught, as text, taken from
/// the thread's register — where the engine keeps it (`vm_core/src/lib.rs`,
/// `Thrown`). `None` when none is pending.
fn take_exception(thread: &mut Thread) -> Option<String> {
    thread.handle_scope(|thread, scope| {
        let (_vm, heap, state) = thread.split();
        let value = state.take_pending_exception_tagged(heap)?;
        let rooted = scope.handle(value);
        let heap = thread.heap();
        match scope.cast::<Object>(heap, rooted.as_tagged(heap)) {
            Some(error) => text_of(thread, &scope, error, EXCEPTION_MESSAGE_PROPERTY)
                .ok()
                .flatten(),
            None => text(heap, rooted.as_tagged(heap)),
        }
    })
}
