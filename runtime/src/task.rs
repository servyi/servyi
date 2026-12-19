//! The loop of one thread (`docs/design.md`, 3).
//!
//! Look the transition up by name and call it with the state; check that the
//! state survives a JSON round trip; store it; ask the LLM; and again — until
//! the transition returns a Result. A fault — a transition the code does not
//! have, an error the transition threw, a state that does not survive the
//! round trip — sends the thread to recovery (2.9) instead of ending it (I7).
//!
//! Everything the thread does outside script — the store, the LLM — happens
//! inside `enter_syscall` (I8).
//!
//! Left out of this increment: subtasks (Q1, Q3) and `recompile()` with its
//! barrier (2.7). So a recovery can repair a state, not the code.

use std::sync::{Arc, Mutex};

use crate::context_id::ContextId;
use bytecode::SourceMode;
use vm::{Compiler, JavascriptCompiler, VM};
use vm::{Handle, HandleScope, Thread};

use crate::context::ContextStore;
use crate::engine::{self, Engine};
use crate::llm::{request, Llm};
use crate::recompile;
use crate::script;

/// The host's part of the script, read by name.
const SHIM: &str = include_str!("shim.js");

/// The global name a thread's report object lives under: the engine id,
/// which never repeats, makes the name one thread's own (M19).
const REPORT_GLOBAL: &str = "__report";
/// The global name a repair's wrapper function lives under, for the one
/// call it gets.
const REPAIR_GLOBAL: &str = "__repair";
const TRANSITION_STEP_GLOBAL: &str = "__run";
const ROUND_TRIP_CHECK_GLOBAL: &str = "__check";
const OUTCOME_KIND_PROPERTY: &str = "kind";
const PROMPT_PROPERTY: &str = "prompt";
const FAULT_PROPERTY: &str = "error";
const SERIALIZED_TEXT_PROPERTY: &str = "text";
const MISMATCH_REPORT_PROPERTY: &str = "report";
/// The state a transition returned, on the report: the host reads it by
/// name and hands it to the next call (M19).
const STATE_PROPERTY: &str = "state";

/// What the shim reports: an outcome that asks the LLM, the thread's
/// Result, a transition the code does not have, an error a transition threw.
const OUTCOME_ASK: &str = "ask";
const OUTCOME_RESULT: &str = "result";
const OUTCOME_MISSING_TRANSITION: &str = "missing";
const OUTCOME_THROWN: &str = "thrown";

/// How many times in a row one fault may go to recovery.
pub const DEFAULT_RECOVERIES: usize = 5;
/// Where the count of faults in a row starts over.
const FAULTS_RESET: usize = 0;

const FAULT_PREFIX: &str = "FAULT: ";
const FAULT_ROUND_TRIP: &str = "FAULT: the state does not survive being stored and restored. The line after this one names the first place where the restored object differs.";
const THE_STATE: &str = "The state, as it is now:";
/// What a recovery asks the LLM (2.9).
///
/// *Assumed* wording, and the fence it asks for is the assumed form of Q14.
/// That the code may be changed from the repair is specified (2.9).
pub const RECOVERY_REQUEST: &str = "Repair this thread so that the fault named in the last message is gone. Reply with exactly one ```js block. Its JavaScript runs in the environment of the state: its `state` argument is this thread's state. Your code may read the state and change it, and it may change the code as well, by defining or altering a transition in `TRANSITIONS`. Write nothing outside the block.";
const FENCE_JS: &str = "```js";
const FENCE_JAVASCRIPT: &str = "```javascript";
const FENCE_CLOSE: &str = "```";

const CTX_THREAD: &str = "the thread is not named by dotted numbers";
const CTX_CODE: &str = "the code does not run";
const CTX_COMPILE: &str = "the code does not compile";
const CTX_NO_CODE: &str = "the code cannot be read";
const CTX_SHIM: &str = "the host's part of the script does not run";
const CTX_START: &str = "the thread cannot start from this state";
const CTX_NO_OBJECT: &str = "the script left no object under this name";
const CTX_NO_TEXT: &str = "the script left no text under this name";
const CTX_NO_KIND: &str = "the host's part of the script reported no outcome";
const CTX_STUCK: &str = "the thread stopped: a fault stayed after every recovery";
const CTX_REPAIR: &str = "the repair the LLM sent did not run";

const QUOTE: char = '\'';
const BACKSLASH: char = '\\';
const LINE_FEED: char = '\n';
const CARRIAGE_RETURN: char = '\r';
const TAB: char = '\t';
/// Line terminators a script's string literal cannot hold as they are.
const LINE_SEPARATOR: char = '\u{2028}';
const PARAGRAPH_SEPARATOR: char = '\u{2029}';
const ESCAPED_QUOTE: &str = "\\'";
const ESCAPED_BACKSLASH: &str = "\\\\";
const ESCAPED_LINE_FEED: &str = "\\n";
const ESCAPED_CARRIAGE_RETURN: &str = "\\r";
const ESCAPED_TAB: &str = "\\t";
/// Before a character's code in a `\u` escape.
const UNICODE_ESCAPE: &str = "\\u";
/// How many hex digits a `\u` escape has.
const UNICODE_DIGITS: usize = 4;

/// What a thread's loop works with, besides the engine thread itself.
#[derive(Clone, Copy)]
struct Within<'a> {
    vm: &'a VM,
    /// The thread's engine id.
    id: u64,
    /// The thread's context id, as its dotted name.
    name: &'a str,
}

/// Runs threads on one engine: each from its state, through its transitions.
pub struct Runner {
    engine: Engine,
    store: Arc<ContextStore>,
    llm: Arc<dyn Llm>,
    recoveries: usize,
    /// Holds the script evaluations that add properties to the shared
    /// global object — the code, the shim, a thread's report object, a
    /// repair's wrapper — to one at a time (M20). A thread waiting for it
    /// waits inside `enter_syscall`, so the engine keeps collecting (I8).
    setup: Mutex<()>,
}

impl Runner {
    /// A runner whose threads ask `llm`.
    pub fn new(engine: Engine, llm: Arc<dyn Llm>) -> Result<Self, String> {
        let store = engine.store().ok_or_else(engine::no_store)?;
        Ok(Self {
            engine,
            store,
            llm,
            recoveries: DEFAULT_RECOVERIES,
            setup: Mutex::new(()),
        })
    }

    /// How many times in a row one fault may go to recovery.
    pub fn recoveries(mut self, recoveries: usize) -> Self {
        self.recoveries = recoveries;
        self
    }

    /// Run the thread `thread` to its Result, as JSON.
    ///
    /// The thread starts from the state an earlier run of it stored
    /// (`agent/states/<ctxid>.json`), and from `initial` — JSON — when no
    /// run did. `thread` is taken up by its name: it is not used up here,
    /// and its ids continue after the ones the earlier run handed out (I1).
    pub fn run(&self, thread: &ContextId, initial: &str) -> Result<String, String> {
        let name = thread.to_string();
        let ctx = ContextId::from_name(&name).ok_or_else(|| format!("{CTX_THREAD}: {name}"))?;
        let mut session = self.engine.attach(ctx)?;
        let within = Within {
            vm: &session.vm(),
            id: session.engine_id(),
            name: &name,
        };
        // this drive counts at the recompile barrier until it ends (2.7) —
        // as a guard, so a drive that panics cannot leave the count wrong
        // and keep the others waiting at a later boundary. The barrier's
        // functions are the guard's methods; the loop gets the guard.
        let drive = self.engine.drive();
        let driven =
            session.scope(|thread, scope| self.drive(thread, &scope, &within, initial, &drive));
        drop(drive);
        driven
    }

    /// The loop, in the thread's outermost handle scope (2.3).
    fn drive(
        &self,
        t: &mut Thread,
        scope: &HandleScope<'_>,
        within: &Within<'_>,
        initial: &str,
        drive: &engine::Drive,
    ) -> Result<String, String> {
        let Within { name, id, .. } = *within;
        // where the thread starts: an earlier run's state, else `initial`
        let stored = self.host(t, || {
            self.store.stored_state(name).map_err(|e| e.to_string())
        })?;
        let start = stored.as_deref().unwrap_or(initial);
        // the report object and the state, on the engine id: one name per
        // thread, so two threads on one engine keep their own (M19)
        let report_name = format!("{REPORT_GLOBAL}_{id}");

        // every evaluation here adds properties to the shared global
        // object: one at a time (M20), the wait inside `enter_syscall`.
        // The file is read under the same hold: a recompile's swap and a
        // drive's setup never interleave (2.7).
        let _one_at_a_time = self.host(t, || {
            Ok(self
                .setup
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner))
        })?;
        let code = self.host(t, || {
            self.store
                .code()
                .map_err(|e| format!("the code cannot be read: {e}"))
        })?;
        script::eval(t, &code).map_err(|e| format!("{CTX_CODE}: {e}"))?;
        script::eval(t, SHIM).map_err(|e| format!("{CTX_SHIM}: {e}"))?;
        script::eval(
            t,
            &format!(
                "globalThis.{report_name} = {{ kind: '', prompt: '', error: '', text: '', report: '', state: JSON.parse({}) }};",
                literal(start)
            ),
        )
        .map_err(|e| format!("{CTX_START}: {e}"))?;
        drop(_one_at_a_time);

        let run = object(t, scope, TRANSITION_STEP_GLOBAL)?;
        let check = object(t, scope, ROUND_TRIP_CHECK_GLOBAL)?;
        let report = object(t, scope, &report_name)?;
        let mut state = state_of(t, scope, report)?;
        let mut in_a_row = 0;
        loop {
            script::call(t, run, &[report, state])?;
            let kind = text(t, scope, report, OUTCOME_KIND_PROPERTY)?;
            // a recompile was asked for: the transition that asked has
            // completed — wait here for the swap (2.7, I4)
            self.recompile_at_boundary(t, within, drive)?;
            match kind.as_str() {
                OUTCOME_ASK => {
                    let prompt = text(t, scope, report, PROMPT_PROPERTY)?;
                    // the state the transition returned, on the report (M19)
                    state = state_of(t, scope, report)?;
                    // the round trip (2.8), and recovery until it passes
                    loop {
                        script::call(t, check, &[report, state])?;
                        let mismatch = text(t, scope, report, MISMATCH_REPORT_PROPERTY)?;
                        if mismatch.is_empty() {
                            break;
                        }
                        let serialized = text(t, scope, report, SERIALIZED_TEXT_PROPERTY)?;
                        let fault =
                            format!("{FAULT_ROUND_TRIP}{LF}{mismatch}{LF}{THE_STATE} {serialized}");
                        in_a_row = self.recover(t, scope, state, within, &fault, in_a_row)?;
                    }
                    // durable before continuing (I3)
                    let serialized = text(t, scope, report, SERIALIZED_TEXT_PROPERTY)?;
                    self.host(t, || {
                        self.store
                            .store_state(name, &serialized)
                            .map_err(|e| e.to_string())
                    })?;
                    // the LLM is asked; its reply joins this thread's context (2.2)
                    self.host(t, || self.ask(within, &prompt))?;
                    in_a_row = FAULTS_RESET;
                }
                OUTCOME_RESULT => return text(t, scope, report, SERIALIZED_TEXT_PROPERTY),
                // a transition the code does not have, or an error it threw
                OUTCOME_MISSING_TRANSITION | OUTCOME_THROWN => {
                    let error = text(t, scope, report, FAULT_PROPERTY)?;
                    let fault = format!("{FAULT_PREFIX}{error}");
                    in_a_row = self.recover(t, scope, state, within, &fault, in_a_row)?;
                }
                _ => return Err(format!("{CTX_NO_KIND}: {kind}")),
            }
        }
    }

    /// A recompile was asked for: the transition that asked has completed
    /// — stand at the boundary until the code is replaced (2.7, I4). Every
    /// drive stands here, outside the VM, inside `enter_syscall`; the last
    /// to arrive replaces the code, and everyone goes on with the new.
    ///
    /// A request whose drive ends on an error before its boundary — a
    /// transition that asks and then throws — is left pending; the next
    /// boundary that comes serves it.
    fn recompile_at_boundary(
        &self,
        t: &mut Thread,
        within: &Within<'_>,
        drive: &engine::Drive,
    ) -> Result<(), String> {
        let swap = self.host(t, || Ok(drive.stand()))?;
        if !swap {
            return Ok(());
        }
        // every other drive stands at the boundary: the code is replaced
        // here, under the setup lock (M20)
        let Within { vm, .. } = *within;
        let pending = drive.asked();
        // the ask's own checks ran at its call site; the swap re-checks,
        // for the code may have moved since — apply, commit, run, and any
        // failure goes to the asking thread's context with the old code
        // left standing. No path leaves the boundary but
        // `recompile_done`.
        let mut failure = None;
        let mut swap_code = None;
        {
            let _one_at_a_time = self.host(t, || {
                Ok(self
                    .setup
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner))
            })?;
            if let Some(pending) = &pending {
                let mut agent = None;
                match self.store.agent_dir() {
                    Some(dir) => agent = Some(dir.to_path_buf()),
                    None => failure = Some(CTX_NO_CODE.to_string()),
                }
                let mut patch_file = None;
                if let Some(agent) = &agent {
                    match recompile::patch_path(agent, &pending.patch) {
                        Ok(path) => patch_file = Some(path),
                        Err(failed) => failure = Some(failed),
                    }
                }
                if failure.is_none() {
                    if let Some(patch_file) = &patch_file {
                        let swap = recompile::Swap::new(
                            patch_file.parent().expect("the agent directory"),
                            patch_file,
                        );
                        match swap.apply() {
                            Ok(code) => swap_code = Some((code, swap)),
                            Err(failed) => failure = Some(failed),
                        }
                    }
                }
            }
            // the patched code is compiled after the swap's commit, and
            // the commit undone when it does not compile — and when it
            // does not run: the agent's script is updated only when the
            // new code is successful, so a throw rewinds exactly as a
            // compile failure does, the old code back, nothing kept
            // (2.7) — all under the setup lock, so no drive meets the
            // commit that is about to be undone
            if let Some((code, swap)) = swap_code.take() {
                match <JavascriptCompiler as Compiler>::compile(
                    vm,
                    &code,
                    SourceMode::Script,
                    vm.source_info(),
                ) {
                    Ok(program) => {
                        if let Err(e) = script::run_program(t, program) {
                            swap.undo();
                            // the new program's effects, as far as the throw
                            // got, are in the globals while the file holds the
                            // old code: the old code is evaluated again, so
                            // the running code and the script of the agent do
                            // not diverge. The code is the re-runnable form —
                            // top-level `var` — for this is a second
                            // evaluation of it in the one engine (M38); when
                            // it cannot be re-run, that failure joins the
                            // report
                            let restored = self
                                .host(t, || {
                                    self.store
                                        .code()
                                        .map_err(|err| format!("{CTX_NO_CODE}: {err}"))
                                })
                                .and_then(|old| {
                                    script::eval(t, &old)
                                        .map_err(|err| format!("{CTX_CODE}: {err}"))
                                });
                            failure = Some(match restored {
                                Ok(()) => format!("the new code does not run: {e}"),
                                Err(also) => format!(
                                    "the new code does not run: {e}; \
                                     and the old code cannot be re-run: {also}"
                                ),
                            });
                        }
                    }
                    Err(e) => {
                        swap.undo();
                        failure = Some(format!("{CTX_COMPILE}: {e}"));
                    }
                }
            } else if failure.is_none() {
                // no recompile to swap: the code as it is, re-run
                if let Ok(code) = self.host(t, || {
                    self.store.code().map_err(|e| format!("{CTX_NO_CODE}: {e}"))
                }) {
                    match <JavascriptCompiler as Compiler>::compile(
                        vm,
                        &code,
                        SourceMode::Script,
                        vm.source_info(),
                    ) {
                        Ok(program) => {
                            if let Err(e) = script::run_program(t, program) {
                                failure = Some(e);
                            }
                        }
                        Err(e) => failure = Some(format!("{CTX_COMPILE}: {e}")),
                    }
                }
            }
            drop(_one_at_a_time);
        }
        // whatever happened, the drives standing at the boundary go on
        drive.done();
        if let (Some(pending), Some(failure)) = (pending, failure) {
            self.host(t, || {
                engine::record_from_host(vm, pending.asker, &failure).map(|_message| ())
            })?;
        }
        Ok(())
    }

    /// Ask the LLM `prompt`, on top of the thread's context (2.2).
    fn ask(&self, within: &Within<'_>, prompt: &str) -> Result<(), String> {
        let context = self
            .store
            .current_context(within.name)
            .map_err(|e| e.to_string())?;
        let reply = self.llm.ask(&request(&context, prompt))?;
        engine::record_from_host(within.vm, within.id, &reply).map(|_message| ())
    }

    /// Recovery (2.9): the fault goes into the thread's context, the LLM is
    /// asked — on this thread, which waits for it — and the JavaScript the
    /// reply carries runs in the environment of the state.
    ///
    /// Says how many faults in a row this makes.
    fn recover(
        &self,
        t: &mut Thread,
        scope: &HandleScope<'_>,
        state: Handle<'_, vm::Object>,
        within: &Within<'_>,
        fault: &str,
        in_a_row: usize,
    ) -> Result<usize, String> {
        let Within { vm, id, name } = *within;
        let repair_name = format!("{REPAIR_GLOBAL}_{id}");
        if in_a_row >= self.recoveries {
            return Err(format!("{CTX_STUCK}{LF}{fault}"));
        }
        self.host(t, || {
            engine::record_from_host(vm, id, fault).map(|_message| ())
        })?;
        let reply = self.host(t, || {
            let context = self
                .store
                .current_context(name)
                .map_err(|e| e.to_string())?;
            self.llm.ask(&request(&context, RECOVERY_REQUEST))
        })?;
        self.host(t, || {
            engine::record_from_host(vm, id, &reply).map(|_message| ())
        })?;
        if let Some(repair) = fenced(&reply) {
            // the repair runs in the environment of the state: the state is
            // the wrapper's argument, no global (M19). The wrapper — and
            // the repair's own code, which may add to TRANSITIONS — touch
            // the shared global object: one at a time (M20).
            let _one_at_a_time = self.host(t, || {
                Ok(self
                    .setup
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner))
            })?;
            let ran = script::eval(
                t,
                &format!("globalThis.{repair_name} = function (state) {{ {repair} }};"),
            )
            .and_then(|()| {
                let wrapper = object(t, scope, &repair_name)?;
                script::call(t, wrapper, &[state])
            });
            drop(_one_at_a_time);
            // a repair that does not run — it does not parse, or it throws —
            // is reported in the context, and the fault is tried again
            if let Err(e) = ran {
                let report = format!("{CTX_REPAIR}: {e}");
                self.host(t, || {
                    engine::record_from_host(vm, id, &report).map(|_message| ())
                })?;
            }
        }
        Ok(in_a_row + 1)
    }

    /// Run host code — the store, the LLM — while the engine keeps
    /// collecting garbage (I8).
    fn host<R>(
        &self,
        t: &mut Thread,
        work: impl FnOnce() -> Result<R, String>,
    ) -> Result<R, String> {
        t.heap().enter_syscall(work)
    }
}

/// The global `name` as an object, rooted — a global the shim leaves.
fn object<'s>(
    t: &mut Thread,
    scope: &'s HandleScope<'_>,
    name: &str,
) -> Result<Handle<'s, vm::Object>, String> {
    script::object(t, scope, name)?.ok_or_else(|| format!("{CTX_NO_OBJECT}: {name}"))
}

/// The state on the thread's report: the host reads it by name and hands
/// it to the next call (M19). The script left none: that is a fault of
/// the host's own part of the script, reported as such.
fn state_of<'s>(
    t: &mut Thread,
    scope: &'s HandleScope<'_>,
    report: Handle<'s, vm::Object>,
) -> Result<Handle<'s, vm::Object>, String> {
    script::object_of(t, scope, report, STATE_PROPERTY)?
        .ok_or_else(|| format!("{CTX_NO_OBJECT}: {STATE_PROPERTY}"))
}

/// The text of the property `name` of `holder`. The script left none: that
/// is a fault of the host's own part of the script, reported as such.
fn text(
    t: &mut Thread,
    scope: &HandleScope<'_>,
    holder: Handle<'_, vm::Object>,
    name: &str,
) -> Result<String, String> {
    let missing = || format!("{CTX_NO_TEXT}: {name}");
    script::text_of(t, scope, holder, name)
        .map_err(|e| format!("{CTX_NO_TEXT}: {name}: {e}"))?
        .ok_or_else(missing)
}

const LF: &str = "\n";

/// The first JavaScript block of `reply`: what stands between a line that
/// opens a `js` fence and the line that closes it. `None` when the reply
/// carries none, or an empty one.
///
/// *Assumed* form (Q14).
fn fenced(reply: &str) -> Option<String> {
    let mut code = String::new();
    let mut inside = false;
    for line in reply.lines() {
        let line = line.trim();
        if inside {
            if line == FENCE_CLOSE {
                return (!code.trim().is_empty()).then_some(code);
            }
            code.push_str(line);
            code.push(LINE_FEED);
        } else if line == FENCE_JS || line == FENCE_JAVASCRIPT {
            inside = true;
        }
    }
    (!code.trim().is_empty()).then_some(code)
}

/// `text` as a string literal of the script's language.
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    out.push(QUOTE);
    for c in text.chars() {
        match c {
            QUOTE => out.push_str(ESCAPED_QUOTE),
            BACKSLASH => out.push_str(ESCAPED_BACKSLASH),
            LINE_FEED => out.push_str(ESCAPED_LINE_FEED),
            CARRIAGE_RETURN => out.push_str(ESCAPED_CARRIAGE_RETURN),
            TAB => out.push_str(ESCAPED_TAB),
            LINE_SEPARATOR | PARAGRAPH_SEPARATOR => out.push_str(&escaped(c)),
            c if c.is_control() => out.push_str(&escaped(c)),
            c => out.push(c),
        }
    }
    out.push(QUOTE);
    out
}

/// A character the script's string literals cannot hold as they are, as a
/// `\u` escape.
fn escaped(c: char) -> String {
    format!(
        "{UNICODE_ESCAPE}{:0width$x}",
        c as u32,
        width = UNICODE_DIGITS
    )
}
