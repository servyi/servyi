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

use std::sync::Arc;

use crate::context_id::ContextId;
use vm::VM;
use vm::{Handle, HandleScope, Thread};

use crate::context::ContextStore;
use crate::engine::{self, Engine};
use crate::llm::{request, Llm};
use crate::script;

/// The host's part of the script, read by name.
const SHIM: &str = include_str!("shim.js");

/// What the shim leaves for the host.
const HOST_REPORT_GLOBAL: &str = "__host";
const TRANSITION_STEP_GLOBAL: &str = "__run";
const ROUND_TRIP_CHECK_GLOBAL: &str = "__check";
const THREAD_STATE_GLOBAL: &str = "state";
/// The global that holds the thread's own context id, for the script.
const THREAD_ID_GLOBAL: &str = "CTX_ID";
const OUTCOME_KIND_PROPERTY: &str = "kind";
const PROMPT_PROPERTY: &str = "prompt";
const FAULT_PROPERTY: &str = "error";
const SERIALIZED_TEXT_PROPERTY: &str = "text";
const MISMATCH_REPORT_PROPERTY: &str = "report";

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
pub const RECOVERY_REQUEST: &str = "Repair this thread so that the fault named in the last message is gone. Reply with exactly one ```js block. Its JavaScript runs in the environment of the state: the global `state` is this thread's state. Your code may read the state and change it, and it may change the code as well, by defining or altering a transition in `TRANSITIONS`. Write nothing outside the block.";
const FENCE_JS: &str = "```js";
const FENCE_JAVASCRIPT: &str = "```javascript";
const FENCE_CLOSE: &str = "```";

const CTX_THREAD: &str = "the thread is not named by dotted numbers";
const CTX_CODE: &str = "the code does not run";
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
        let code = self
            .store
            .code()
            .map_err(|e| format!("the code cannot be read: {e}"))?;
        let name = thread.to_string();
        let ctx = ContextId::from_name(&name).ok_or_else(|| format!("{CTX_THREAD}: {name}"))?;
        let mut session = self.engine.attach(ctx)?;
        let within = Within {
            vm: &session.vm(),
            id: session.engine_id(),
            name: &name,
        };
        session.scope(|thread, scope| self.drive(thread, &scope, &within, &code, initial))
    }

    /// The loop, in the thread's outermost handle scope (2.3).
    fn drive(
        &self,
        t: &mut Thread,
        scope: &HandleScope<'_>,
        within: &Within<'_>,
        code: &str,
        initial: &str,
    ) -> Result<String, String> {
        let Within { name, .. } = *within;
        script::eval(t, code).map_err(|e| format!("{CTX_CODE}: {e}"))?;
        script::eval(t, SHIM).map_err(|e| format!("{CTX_SHIM}: {e}"))?;
        script::eval(
            t,
            &format!("globalThis.{THREAD_ID_GLOBAL} = {};", literal(name)),
        )?;

        // where the thread starts: an earlier run's state, else `initial`
        let stored = self.host(t, || {
            self.store.stored_state(name).map_err(|e| e.to_string())
        })?;
        let start = stored.as_deref().unwrap_or(initial);
        script::eval(
            t,
            &format!(
                "globalThis.{THREAD_STATE_GLOBAL} = JSON.parse({});",
                literal(start)
            ),
        )
        .map_err(|e| format!("{CTX_START}: {e}"))?;

        let run = self.object(t, scope, TRANSITION_STEP_GLOBAL)?;
        let check = self.object(t, scope, ROUND_TRIP_CHECK_GLOBAL)?;
        let mut in_a_row = 0;
        loop {
            // read again every time: a repair may have replaced the object
            let state = self.object(t, scope, THREAD_STATE_GLOBAL)?;
            script::call(t, run, Some(state))?;
            let host = self.object(t, scope, HOST_REPORT_GLOBAL)?;
            let kind = self.text(t, scope, host, OUTCOME_KIND_PROPERTY)?;
            match kind.as_str() {
                OUTCOME_ASK => {
                    let prompt = self.text(t, scope, host, PROMPT_PROPERTY)?;
                    // the round trip (2.8), and recovery until it passes
                    loop {
                        script::call(t, check, None)?;
                        let report = self.text(t, scope, host, MISMATCH_REPORT_PROPERTY)?;
                        if report.is_empty() {
                            break;
                        }
                        let text = self.text(t, scope, host, SERIALIZED_TEXT_PROPERTY)?;
                        let fault = format!("{FAULT_ROUND_TRIP}{LF}{report}{LF}{THE_STATE} {text}");
                        in_a_row = self.recover(t, within, &fault, in_a_row)?;
                    }
                    // durable before continuing (I3)
                    let text = self.text(t, scope, host, SERIALIZED_TEXT_PROPERTY)?;
                    self.host(t, || {
                        self.store
                            .store_state(name, &text)
                            .map_err(|e| e.to_string())
                    })?;
                    // the LLM is asked; its reply joins this thread's context (2.2)
                    self.host(t, || self.ask(within, &prompt))?;
                    in_a_row = FAULTS_RESET;
                }
                OUTCOME_RESULT => return self.text(t, scope, host, SERIALIZED_TEXT_PROPERTY),
                // a transition the code does not have, or an error it threw
                OUTCOME_MISSING_TRANSITION | OUTCOME_THROWN => {
                    let error = self.text(t, scope, host, FAULT_PROPERTY)?;
                    let fault = format!("{FAULT_PREFIX}{error}");
                    in_a_row = self.recover(t, within, &fault, in_a_row)?;
                }
                _ => return Err(format!("{CTX_NO_KIND}: {kind}")),
            }
        }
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
        within: &Within<'_>,
        fault: &str,
        in_a_row: usize,
    ) -> Result<usize, String> {
        let Within { vm, id, name } = *within;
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
            if let Err(e) = script::eval(t, &repair) {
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

    /// The global `name` as an object, rooted.
    fn object<'s>(
        &self,
        t: &mut Thread,
        scope: &'s HandleScope<'_>,
        name: &str,
    ) -> Result<Handle<'s, vm::Object>, String> {
        script::object(t, scope, name)?.ok_or_else(|| format!("{CTX_NO_OBJECT}: {name}"))
    }

    /// The text of the property `name` of `holder`. The script left none:
    /// that is a fault of the host's own part of the script, reported as such.
    fn text(
        &self,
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
