//! The engine (`docs/design.md`, 2.1 and 2.3): one VM with one heap, and the
//! host functions the script sees (2.6).
//!
//! A host function is a plain function pointer, so everything it needs
//! lives in the host runtime's per-VM state: the context store, and the
//! context id each engine thread joined under. The engine keeps that id: the
//! script's `record` mints message ids from it.

use std::iter::zip;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::context_id::ContextId;
use dashmap::DashMap;
use mark_sweep::{MarkSweep, MarkSweepConfig};
use vm::{
    Args, CallInfo, DefaultInterpreter, EdgeVisitable, HostCtx, JSRuntime, JavascriptCompiler,
    NativeFn, Object, PropertyDescriptor, Runtime, RuntimeId, SetupError, Tagged, Value, VmCore,
    VM,
};

use crate::context::ContextStore;
use crate::recompile;
use crate::script;

/// The host runtime's slot among the engine's runtimes: the core is 0, JS 1.
const HOST_ID: RuntimeId = RuntimeId(2);
/// What takes the engine's tools off the global object, where the engine put
/// them for every script: they are not the script's (design, M21).
// The deletion stands on the tools being installed unconditionally at
// this revision: `VmCore::setup` calls `KetteTools::install` for every
// embedder (vm_core/src/intrinsics.rs:262), with no opt-out. An upgrade
// of the engine can move exactly that — TriedAngle/KetteVM#117 asks for
// the tools to become opt-in — and then this deletion, and the M21 fact
// it stands on, must be revisited.
#[servyi::dependson(kettevm = "c856ff7")]
const REMOVE_ENGINE_TOOLS: &str = "delete globalThis.KetteTools;";

/// The host's per-VM state.
#[derive(Debug, Default)]
pub struct Host {
    /// Set once, by [`Engine::new`], before the VM is shared.
    store: OnceLock<Arc<ContextStore>>,
    /// The context id of every engine thread that joined, by engine id.
    /// Shared as `Arc`: the id's child counter is one counter, not a copy.
    threads: DashMap<u64, Arc<ContextId>>,
    /// What a host function could not do. The host drains it.
    failures: Mutex<Vec<String>>,
    /// The recompile barrier (2.7, I4), shared with every drive's
    /// [`Drive`] guard.
    barrier: Arc<Barrier>,
    /// The file API's descriptors (#24): what `openSync` handed out.
    pub(crate) fds: Mutex<crate::fs::FdTable>,
    /// The `Stats`/`Dirent` method natives' indices, for the instances —
    /// set once, by this setup, before `install` runs.
    method_indices: std::sync::OnceLock<[vm::NativeIndex; crate::fs::METHOD_COUNT]>,
}

/// No drive stands at the recompile boundary: the swap is over.
const NO_DRIVE_STANDING: usize = 0;

/// The recompile barrier's shared state (2.7, I4): what the drives and
/// the host see together.
#[derive(Debug, Default)]
struct Barrier {
    /// The barrier's state.
    state: Mutex<Drives>,
    /// Wakes the drives standing at the boundary.
    released: Condvar,
}

/// The state of the recompile barrier.
#[derive(Debug, Default)]
struct Drives {
    /// The drives that began and have not ended.
    running: usize,
    /// Those of them standing at the recompile boundary.
    parked: usize,
    /// The recompile asked for, when one is: the patch to apply, and the
    /// engine id of the asking thread — the one the failures are
    /// reported to.
    pending: Option<Pending>,
}

/// A recompile asked for, waiting for its swap.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    /// The engine id of the asking thread.
    pub(crate) asker: u64,
    /// The patch, as the script named it — under the agent's tree.
    pub(crate) patch: String,
}

impl Host {
    /// The method natives' indices, set once at setup, read by every
    /// `Stats` and `Dirent` the host builds.
    pub(crate) fn method_indices(&self) -> [vm::NativeIndex; crate::fs::METHOD_COUNT] {
        self.method_indices
            .get()
            .copied()
            .expect("the fs methods are installed at setup")
    }

    /// Set once, by this setup, before `install` runs.
    pub(crate) fn set_method_indices(&self, indices: [vm::NativeIndex; crate::fs::METHOD_COUNT]) {
        let _set = self.method_indices.set(indices);
    }

    /// The store, once [`Engine::new`] set it.
    fn store(&self) -> Option<&Arc<ContextStore>> {
        self.store.get()
    }

    /// The context id `engine_id` joined under.
    fn thread(&self, engine_id: u64) -> Option<String> {
        self.threads.get(&engine_id).map(|ctx| ctx.to_string())
    }

    fn fail(&self, failure: String) {
        // a poisoned lock still holds the failures so far
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        failures.push(failure);
    }

    /// The failures since the last call.
    fn drain(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .failures
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// The ask of a drive's native (2.7): a native executing is inside a
    /// drive's transition, whose guard stands on the Rust stack that
    /// called it — the ask is [`Drive::request`] against the barrier
    /// that guard holds.
    fn ask_of_drive(&self, pending: Pending) -> Result<(), String> {
        Drive::request(&self.barrier, pending)
    }
}

/// One drive's hold on the recompile barrier (2.7, I4): taken by
/// [`Engine::drive`], which counts the drive in as the guard is made —
/// and released when the guard is dropped, however the drive ends. The
/// count's two ends live here, and nowhere else: a panic unwinds through
/// the `Drop`, so the count cannot be left wrong. Every drive-related
/// function is a method on the guard: asking for the swap, reading what
/// is asked, standing at the boundary, and releasing it.
pub(crate) struct Drive {
    barrier: Arc<Barrier>,
}

impl Drive {
    /// Count a drive in, holding the barrier it joins: the guard's own
    /// constructor, called by [`Engine::drive`].
    fn begin(barrier: &Arc<Barrier>) -> Self {
        let mut drives = barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drives.running += 1;
        Self {
            barrier: Arc::clone(barrier),
        }
    }

    /// The ask for a recompile (2.7): the swap is not immediate — the
    /// transition that asked runs to completion, and the drive stands at
    /// its next boundary until the code is replaced. The first ask wins:
    /// a second, while one is waiting for its swap, is refused — the
    /// asking thread is told a code change is already in progress.
    /// A drive asks from its native, `recompile()`, which executes
    /// inside a transition but cannot reach the guard on the Rust stack
    /// above it — so the ask is made against the barrier the guard
    /// holds, and it is the guard's own function that does it.
    fn request(barrier: &Barrier, pending: Pending) -> Result<(), String> {
        let mut drives = barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if drives.pending.is_some() {
            return Err("a code change is already in progress".to_string());
        }
        drives.pending = Some(pending);
        Ok(())
    }

    /// The recompile asked for, when one is.
    pub(crate) fn asked(&self) -> Option<Pending> {
        self.barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .clone()
    }

    /// Stand at the recompile boundary, inside `enter_syscall` (2.7,
    /// I4). `true` for the one drive that found every other standing
    /// there — it replaces the code and calls [`Drive::done`]; `false`
    /// for the rest, released by that call.
    pub(crate) fn stand(&self) -> bool {
        let mut drives = self
            .barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if drives.pending.is_none() {
            return false;
        }
        drives.parked += 1;
        loop {
            if drives.pending.is_none() {
                return false;
            }
            if drives.parked >= drives.running {
                return true;
            }
            drives = self
                .barrier
                .released
                .wait(drives)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// The code was replaced — or could not be: the drives standing at
    /// the boundary go on.
    pub(crate) fn done(&self) {
        let mut drives = self
            .barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drives.pending = None;
        drives.parked = NO_DRIVE_STANDING;
        self.barrier.released.notify_all();
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let mut drives = self
            .barrier
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drives.running = drives.running.saturating_sub(1);
        self.barrier.released.notify_all();
    }
}

impl Host {
    /// The fault: every thread's id, for the fan-out.
    pub(crate) fn thread_ids(&self) -> Vec<u64> {
        self.threads.iter().map(|entry| *entry.key()).collect()
    }

    /// The fault: a record routed at a thread by its id.
    pub(crate) fn fan_record(&self, engine_id: u64, text: &str) -> Result<String, String> {
        match (self.store(), self.threads.get(&engine_id)) {
            (Some(store), Some(thread)) => store.record(&thread, text).map_err(|e| e.to_string()),
            _ => Err(NO_CONTEXT.to_string()),
        }
    }
}

impl Runtime for Host {
    const ID: RuntimeId = HOST_ID;

    fn setup(vm: &mut VM, state: &mut Self) -> Result<(), SetupError> {
        // Every native is registered before any thread attaches: an attached
        // thread holds a clone of the VM, and `register_native` refuses a
        // shared one (`vm_core/src/lib.rs`).
        let indices = FUNCTIONS.map(|entry| vm.register_native((entry.native)()));
        let fs_indices = crate::fs::FUNCTIONS.map(|entry| vm.register_native((entry.native)()));
        let fs_methods = crate::fs::METHODS.map(|entry| vm.register_native((entry.native)()));
        let mut thread = vm.attach();
        thread.handle_scope(|thread, scope| -> Result<(), SetupError> {
            for (entry, index) in zip(FUNCTIONS, indices) {
                let text = thread.intern(&scope, entry.name);
                let heap = thread.heap();
                let property = scope.handle(text.as_tagged(heap).erase().as_name());
                let function = Object::native_function(heap, &scope, index, entry.arity);
                let global = vm.known().global_object.get_handle(heap, &scope);
                // `false` when the global object refused the property: the
                // script would not find the function
                let defined = Object::define_own_property_ordinary(
                    heap,
                    &scope,
                    global,
                    property,
                    PropertyDescriptor::method(function.erase()),
                )
                .map_err(|_| SetupError)?;
                if !defined {
                    return Err(SetupError);
                }
            }
            // The file API of Node (#24), installed before any script runs
            state.set_method_indices(fs_methods);
            crate::fs::install(vm, thread, &scope, fs_indices);
            // The engine's tools are not the script's: `KetteTools.evalFile` reads
            // a file of the host's for whoever calls it, outside any root (design,
            // M21). Taken off the global object once, before any script runs —
            // the one global object every thread has (M19).
            script::eval(thread, REMOVE_ENGINE_TOOLS).map_err(|_| SetupError)?;
            Ok(())
        })
    }
}

/// A host function as the script sees it: its name, how many arguments it
/// takes, and the function itself.
#[derive(Clone, Copy)]
struct Entry {
    name: &'static str,
    arity: u32,
    native: fn() -> NativeFn,
}

/// One entry in [`FUNCTIONS`]. The native is produced by a function, so that
/// the table can be a constant.
const fn entry(name: &'static str, arity: u32, native: fn() -> NativeFn) -> Entry {
    Entry {
        name,
        arity,
        native,
    }
}

/// How many host functions there are.
const FUNCTION_COUNT: usize = 9;

/// Every host function, in the order the design lists them (2.6).
const FUNCTIONS: [Entry; FUNCTION_COUNT] = [
    entry("record", 1, || record),
    entry("summarize", 2, || summarize),
    entry("forget", 1, || forget),
    entry("unfold", 1, || unfold),
    entry("send", 3, || send),
    entry("get_current_context", 1, || current_context),
    entry("context_id", 0, || context_id),
    entry("recompile", 0, || recompile),
    entry("get_content", 1, || content),
];

impl EdgeVisitable for Host {
    fn visit_edges(&self, _visitor: &mut dyn vm::Visitor) {}
}

/// What a host function hands back to the script.
enum Outcome {
    Nothing,
    Text(String),
    Undefined,
}

/// What a host function reports: an outcome, or what stopped it.
type Reported = Result<Outcome, String>;

const FIRST_ARGUMENT: usize = 0;
const SECOND_ARGUMENT: usize = 1;
const THIRD_ARGUMENT: usize = 2;
/// How many arguments name no thread: `get_current_context` called with
/// none asks for the calling thread's own.
const NO_THREAD_NAMED: usize = 0;
const NO_STORE: &str = "the engine has no store";
/// What a recompile without its patch argument says.
const MISSING_PATCH: &str = "recompile: the patch is missing";
const NO_CONTEXT: &str = "the calling thread has not joined the store";
/// What an ask without an agent directory says.
const NO_AGENT_DIR: &str = "the agent's directory is not there";

/// The calling thread, with the store it joined — or what stopped the call.
/// For the host functions that act on the thread that called them.
fn caller(ctx: &HostCtx<'_>) -> Result<(Arc<ContextStore>, Arc<ContextId>), String> {
    let host = ctx.runtime::<Host>();
    match (host.store(), host.threads.get(&ctx.state.id())) {
        (Some(store), Some(thread)) => Ok((Arc::clone(store), Arc::clone(&thread))),
        (None, _) => Err(NO_STORE.to_string()),
        (_, None) => Err(NO_CONTEXT.to_string()),
    }
}

/// The store, without the calling thread — for the host functions that
/// name their thread or message in their arguments.
fn store_only(ctx: &HostCtx<'_>) -> Result<Arc<ContextStore>, String> {
    ctx.runtime::<Host>()
        .store()
        .map(Arc::clone)
        .ok_or_else(|| NO_STORE.to_string())
}

/// `record(text) -> string`: a new message of the calling thread, which
/// sees it in full. Returns the message's context id.
fn record<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let text = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let reported = caller(&ctx).and_then(|(store, thread)| match text {
        Some(text) => store
            .record(&thread, &text)
            .map(Outcome::Text)
            .map_err(|e| e.to_string()),
        None => Err("record: the text is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// `summarize(msg ctx id, summary)`: the calling thread sees the summary in
/// place of the full text.
fn summarize<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let message = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let summary = argument(&*ctx.heap, &args, SECOND_ARGUMENT);
    let reported = caller(&ctx).and_then(|(store, thread)| match (message, summary) {
        (Some(message), Some(summary)) => store
            .summarize(&thread.to_string(), &message, &summary)
            .map(|()| Outcome::Nothing)
            .map_err(|e| e.to_string()),
        _ => Err("summarize: a message id or the summary is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// `forget(msg ctx id)`: the message is no longer visible to the calling
/// thread.
///
/// Registered as `forget`: `delete` is a JavaScript keyword and `delete(x)` is
/// the operator, so no function can be called under that name from script.
fn forget<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let message = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let reported = caller(&ctx).and_then(|(store, thread)| match message {
        Some(message) => store
            .delete(&thread.to_string(), &message)
            .map(|()| Outcome::Nothing)
            .map_err(|e| e.to_string()),
        None => Err("forget: the message id is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// `unfold(ctx id)`: the calling thread sees the full text again.
fn unfold<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let message = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let reported = caller(&ctx).and_then(|(store, thread)| match message {
        Some(message) => store
            .unfold(&thread.to_string(), &message)
            .map(|()| Outcome::Nothing)
            .map_err(|e| e.to_string()),
        None => Err("unfold: the context id is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// `send(msg ctx id, thread ctx id, summary?)`: the message becomes visible
/// to that thread.
fn send<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let message = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let thread = argument(&*ctx.heap, &args, SECOND_ARGUMENT);
    let summary = argument(&*ctx.heap, &args, THIRD_ARGUMENT);
    let reported = store_only(&ctx).and_then(|store| match (message, thread) {
        (Some(message), Some(thread)) => store
            .send(&message, &thread, summary.as_deref())
            .map(|()| Outcome::Nothing)
            .map_err(|e| e.to_string()),
        _ => Err("send: the message id or the thread is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// `get_current_context([thread ctx id]) -> string`: that thread's
/// context. With no argument, the calling thread's own — its id is not
/// named for the script; the script asks `context_id()` for that.
fn current_context<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let reported = if args.len() == NO_THREAD_NAMED {
        caller(&ctx).and_then(|(store, thread)| {
            store
                .current_context(&thread.to_string())
                .map(Outcome::Text)
                .map_err(|e| e.to_string())
        })
    } else {
        let thread = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
        store_only(&ctx).and_then(|store| match thread {
            Some(thread) => store
                .current_context(&thread)
                .map(Outcome::Text)
                .map_err(|e| e.to_string()),
            None => Err("get_current_context: the thread is missing".to_string()),
        })
    };
    finish(ctx, host, reported)
}

/// `context_id() -> string`: the context id of the calling thread, as its
/// dotted name. A thread's own id is the script's to learn; another
/// thread's context it asks for by name.
fn context_id<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let reported = match host.threads.get(&ctx.state.id()) {
        Some(thread) => Ok(Outcome::Text(thread.to_string())),
        None => Err(NO_CONTEXT.to_string()),
    };
    finish(ctx, host, reported)
}

/// `recompile(patch, message?)`: ask for the code to be recompiled
/// (2.7). The patch is a git diff against the committed code, named
/// under the agent's tree. Applying it is the version check — here, at
/// the asking site: a patch that does not apply, because the code moved
/// on from the base it was made against, shares git's message with the
/// asking thread and is rejected. A patch that applies is taken — the
/// first ask wins, a second while one waits is refused — and the swap
/// happens at the drive boundaries: applied, committed as
/// `servyi-runtime`, and run.
fn recompile<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let asker = ctx.state.id();
    let patch = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    // what stopped the ask, if anything: reported to the asking thread's
    // context, where the recovery that asked can read it
    if let Some(failure) = ask_for_recompile(&ctx, host, asker, patch) {
        let HostCtx { vm, .. } = ctx;
        let _reported = record_from_host(vm, asker, &failure);
    }
    finish(ctx, host, Ok(Outcome::Undefined))
}

/// Take one `recompile(patch, message?)` ask: the patch named under the
/// agent's tree, checked against the code as it is, then taken — the
/// first ask wins. The failure says why the ask was rejected.
fn ask_for_recompile(
    ctx: &HostCtx<'_>,
    host: &Host,
    asker: u64,
    patch: Option<String>,
) -> Option<String> {
    // no ask is made silently: every way the ask could not even be
    // considered is a failure the asking thread reads (M45)
    let (store, _thread) = match caller(ctx) {
        Ok(joined) => joined,
        Err(failed) => return Some(format!("recompile: {failed}")),
    };
    let Some(patch) = patch else {
        return Some(MISSING_PATCH.to_string());
    };
    let Some(dir) = store.agent_dir() else {
        return Some(NO_AGENT_DIR.to_string());
    };
    let agent = dir.to_path_buf();
    let patch_file = match recompile::patch_path(&agent, &patch) {
        Ok(patch_file) => patch_file,
        Err(failed) => return Some(failed),
    };
    // the version check: a patch that fails to apply — because the code
    // moved on from the base it was made against — is shared and
    // rejected, nothing taken
    if let Err(failed) = recompile::checks(&agent, &patch_file) {
        return Some(format!("the patch does not apply: {failed}"));
    }
    host.ask_of_drive(Pending { asker, patch }).err()
}

/// `get_content(msg ctx id) -> string`: the full text of the message, or
/// `undefined` when there is no such message.
fn content<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let message = argument(&*ctx.heap, &args, FIRST_ARGUMENT);
    let reported = store_only(&ctx).and_then(|store| match message {
        Some(message) => Ok(store
            .content(&message)
            .map_or(Outcome::Undefined, Outcome::Text)),
        None => Err("get_content: the message id is missing".to_string()),
    });
    finish(ctx, host, reported)
}

/// Argument `index` of a call, when it is a string.
fn argument(heap: &vm::Heap, args: &Args, index: usize) -> Option<String> {
    text(heap, args.get_handle(heap, index).as_tagged(heap))
}

/// The Rust text of a script string, whichever of the engine's three string
/// representations it is (`vm_core/src/objects/string.rs`).
fn text(heap: &vm::Heap, value: Tagged<'_, Value>) -> Option<String> {
    vm::StringRef::try_from(heap, value).map(|string| string.to_rust_string(heap))
}

/// Hand a report back to the script. What stopped a host function is kept
/// for the host; the script gets `undefined`.
fn finish<'a>(ctx: HostCtx<'a>, host: &Host, reported: Reported) -> Tagged<'a, Value> {
    let outcome = match reported {
        Ok(outcome) => outcome,
        Err(failure) => {
            host.fail(failure);
            Outcome::Undefined
        }
    };
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| match outcome {
        Outcome::Nothing | Outcome::Undefined => vm.known().undefined.get(heap).erase(),
        Outcome::Text(text) => vm
            .interner()
            .intern_str(heap, &scope, &text)
            .as_tagged(heap)
            .erase(),
    })
}

const NO_HEAP: &str = "the engine could not create its heap";
const NO_CORE: &str = "the engine's core could not be installed";
const NO_JS: &str = "the JavaScript runtime could not be installed";
const NO_HOST: &str = "the host functions could not be installed";
const TWO_STORES: &str = "the engine was given two stores";

/// The store the engine was not given, as the report of that.
pub(crate) fn no_store() -> String {
    NO_STORE.to_string()
}

/// `record(text)` for the thread with the engine id `engine_id`, called
/// from the host rather than from script.
pub(crate) fn record_from_host(vm: &VM, engine_id: u64, text: &str) -> Result<String, String> {
    let host = vm.runtime::<Host>();
    match (host.store(), host.threads.get(&engine_id)) {
        (Some(store), Some(thread)) => store.record(&thread, text).map_err(|e| e.to_string()),
        _ => Err(NO_CONTEXT.to_string()),
    }
}
/// The engine: one VM with one heap. A clone shares it.
#[derive(Clone)]
pub struct Engine {
    vm: VM,
}

impl Engine {
    /// An engine whose host functions keep the context store `store`.
    pub fn new(store: Arc<ContextStore>) -> Result<Self, String> {
        let vm = VM::new::<MarkSweep, DefaultInterpreter>(MarkSweepConfig::default())
            .map_err(|_| NO_HEAP.to_string())?
            .add::<VmCore>()
            .map_err(|_| NO_CORE.to_string())?
            .add::<JSRuntime>()
            .map_err(|_| NO_JS.to_string())?
            .add::<Host>()
            .map_err(|_| NO_HOST.to_string())?;
        vm.runtime::<Host>()
            .store
            .set(store)
            .map_err(|_| TWO_STORES.to_string())?;
        Ok(Self { vm })
    }

    /// What the host functions could not do since the last call.
    pub fn drain_failures(&self) -> Vec<String> {
        self.vm.runtime::<Host>().drain()
    }

    /// A drive counts at the recompile barrier until it ends (2.7, I4):
    /// the count is taken as the guard is made and released when it is
    /// dropped — however the drive ends. The drive's functions — asking,
    /// standing, releasing — are the guard's methods.
    pub(crate) fn drive(&self) -> Drive {
        Drive::begin(&self.vm.runtime::<Host>().barrier)
    }

    /// The context store the host functions keep.
    pub fn store(&self) -> Option<Arc<ContextStore>> {
        self.vm.runtime::<Host>().store().cloned()
    }

    /// A thread joins the engine under the context id `ctx`. It sees no
    /// message yet.
    ///
    /// The engine keeps `ctx`. When an earlier run of this thread left ids
    /// behind, the ids it hands out from now on come after them: no id is
    /// used twice (I1).
    pub fn attach(&self, ctx: ContextId) -> Result<Session, String> {
        let host = self.vm.runtime::<Host>();
        let store = host.store().ok_or_else(|| NO_STORE.to_string())?;
        store.register(&ctx).map_err(|e| e.to_string())?;
        ctx.resume_after(store.last_child(&ctx.to_string()));
        // A fresh engine thread every time. `VM::attach` hands back the
        // calling OS thread's cached thread state, so two sessions created on
        // one OS thread would be one engine thread, sharing everything a
        // thread state holds.
        let id = self.vm.next_thread_id();
        let state = self
            .vm
            .attach()
            .handle_scope(|probe, _scope| Arc::new(vm::ThreadState::new(probe.heap(), id)));
        self.vm.register_thread_state(&state);
        let session = Session {
            thread: self.vm.attach_with_state(state),
        };
        // `next_thread_id` counts up and never repeats (`vm_core/src/
        // threading.rs`), so a fresh engine id has no previous thread
        let _previous = host.threads.insert(session.engine_id(), Arc::new(ctx));
        Ok(session)
    }
}

/// A Rust thread's hold on the engine.
pub struct Session {
    pub(crate) thread: vm::Thread,
}

impl Session {
    /// The engine's id of this thread.
    pub fn engine_id(&self) -> u64 {
        self.thread.state().id()
    }

    /// Run `source` as a script.
    pub fn eval(&mut self, source: &str) -> Result<(), String> {
        script::eval(&mut self.thread, source)
    }

    /// Run `source` and return the small integer it evaluates to.
    pub fn eval_number(&mut self, source: &str) -> Result<Option<i64>, String> {
        self.thread
            .eval::<JavascriptCompiler>(source)
            .map(|value| value.to_i64())
            .map_err(|e| e.to_string())
    }

    /// Run `with` on this thread and a handle scope that lives as long as
    /// the call: the outermost scope of a loop that keeps handles (2.3).
    pub(crate) fn scope<R>(
        &mut self,
        with: impl for<'s> FnOnce(&mut vm::Thread, vm::HandleScope<'s>) -> R,
    ) -> R {
        self.thread.handle_scope(with)
    }

    /// The text of the global property `name`, or `None` when there is no
    /// such property or it is not a string ([`script`]).
    pub fn global_text(&mut self, name: &str) -> Result<Option<String>, String> {
        self.scope(|thread, scope| script::text_of_global(thread, &scope, name))
    }

    /// The engine this thread runs on. A clone of the handle to it.
    pub(crate) fn vm(&self) -> VM {
        self.thread.vm().clone()
    }

    /// The context id of this thread, as its dotted name.
    pub fn context_id(&self) -> Result<String, String> {
        self.thread
            .vm()
            .runtime::<Host>()
            .thread(self.engine_id())
            .ok_or_else(|| NO_CONTEXT.to_string())
    }

    /// `record(text)` as the host would call it: a new message of this
    /// thread, which sees it in full. The message's context id.
    pub fn record(&self, text: &str) -> Result<String, String> {
        record_from_host(self.thread.vm(), self.engine_id(), text)
    }

    /// This thread's context (2.5).
    pub fn context(&self) -> Result<String, String> {
        let name = self.context_id()?;
        self.thread
            .vm()
            .runtime::<Host>()
            .store()
            .ok_or_else(|| NO_STORE.to_string())?
            .current_context(&name)
            .map_err(|e| e.to_string())
    }

    /// What the host functions could not do since the last call.
    pub fn drain_failures(&self) -> Vec<String> {
        self.thread.vm().runtime::<Host>().drain()
    }
}
