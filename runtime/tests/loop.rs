//! The loop of one thread (`docs/design.md`, 3), against an LLM that answers
//! from a script.
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{json, Value};

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::Engine;
use servyi_runtime::llm::Llm;
use servyi_runtime::task::Runner;

const NO_REPLY: &str = "the scripted LLM has no reply left";
const AFTER_EVERY_RECOVERY: &str = "after every recovery";
const RUNTIME_DIR: &str = "agent";
const CODE: &str = "code.ts";
const STATES: &str = "states";
const TWICE: usize = 2;

/// What the context makes of a message: its block.
fn block(id: &str, text: &str) -> String {
    format!("--- {id} ---\n{text}\n")
}

/// An LLM that answers from a script — one reply per ask, in order — and
/// keeps what it was asked.
struct Scripted {
    replies: Mutex<VecDeque<String>>,
    asked: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(replies: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.iter().map(|r| r.to_string()).collect()),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl Llm for Scripted {
    fn ask(&self, text: &str) -> Result<String, String> {
        self.asked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(text.to_string());
        let mut replies = self.replies.lock().unwrap_or_else(|p| p.into_inner());
        replies.pop_front().ok_or_else(|| NO_REPLY.to_string())
    }
}

/// An LLM that, when asked, reads the thread's state off the disk first.
struct Watching {
    states: PathBuf,
    thread: String,
    seen: Mutex<Vec<Value>>,
}

impl Llm for Watching {
    fn ask(&self, _text: &str) -> Result<String, String> {
        let file = self.states.join(format!("{}.json", self.thread));
        let stored = read(&file);
        let state = serde_json::from_str(stored.trim()).expect("the stored state is JSON");
        self.seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(state);
        Ok("a reply".to_string())
    }
}

/// A new thread's id.
fn thread() -> ContextId {
    ContextId::root().new_child()
}

/// Put the code where the runtime reads it.
fn with_code(dir: &Path, code: &str) {
    let agent = dir.join(RUNTIME_DIR);
    std::fs::create_dir_all(&agent).expect("the runtime directory");
    std::fs::write(agent.join(CODE), code).expect("the code is written");
}

/// A runner on a fresh engine over `dir`.
fn runner(dir: &Path, llm: Arc<dyn Llm>) -> Runner {
    let store = Arc::new(ContextStore::open(dir).expect("the store opens"));
    let engine = Engine::new(store).expect("the engine starts");
    Runner::new(engine, llm).expect("a runner")
}

/// A file's text. The runtime wrote the file, so not finding it is its fault.
fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}", path.display()))
        .expect("the file can be read")
}

/// A file under the runtime directory, parsed.
fn stored(dir: &Path, name: &str) -> Value {
    let text = read(&dir.join(RUNTIME_DIR).join(name));
    serde_json::from_str(text.trim())
        .map_err(|e| format!("{name}: {text:?}: {e}"))
        .expect("the file holds JSON")
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text)
        .map_err(|e| format!("not JSON: {text:?}: {e}"))
        .expect("JSON")
}

const COUNTING: &str = "
var TRANSITIONS = {
  ask: function (s) {
    return ['prompt ' + s.n, { next_transition: s.n < LIMIT ? 'ask' : 'use', n: s.n + 1 }];
  },
  use: function (s) { return { n: s.n, context: get_current_context() }; }
};
var LIMIT = 2;
";
const START_AT_ONE: &str = r#"{"next_transition":"ask","n":1}"#;

/// An LLM that answers with the whole ask: a thread's reply names its own
/// context, so two threads running at once can be told apart whatever the
/// interleaving.
struct Echo;

impl Llm for Echo {
    fn ask(&self, text: &str) -> Result<String, String> {
        Ok(text.to_string())
    }
}

#[test]
fn two_threads_on_one_engine_keep_their_own_states_and_contexts() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), COUNTING);
    let first = thread();
    let second = thread();
    let first_id = first.to_string();
    let second_id = second.to_string();

    // one engine, two OS threads, one shared global object (M19): what is
    // one thread's must not reach the other's
    let runner = runner(dir.path(), Arc::new(Echo));
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&first, START_AT_ONE));
        let two = scope.spawn(|| runner.run(&second, START_AT_ONE));
        (
            one.join().expect("the first thread's run"),
            two.join().expect("the second thread's run"),
        )
    });

    // each thread's Result carries its own state and its own context
    assert_eq!(
        json_of(&a.expect("the first thread finishes")),
        json!({
            "n": 3,
            "context": format!(
                "{}{}",
                block(&format!("{first_id}.1"), "prompt 1"),
                block(
                    &format!("{first_id}.2"),
                    &format!("{}\n\nprompt 2", block(&format!("{first_id}.1"), "prompt 1"))
                ),
            ),
        })
    );
    assert_eq!(
        json_of(&b.expect("the second thread finishes")),
        json!({
            "n": 3,
            "context": format!(
                "{}{}",
                block(&format!("{second_id}.1"), "prompt 1"),
                block(
                    &format!("{second_id}.2"),
                    &format!("{}\n\nprompt 2", block(&format!("{second_id}.1"), "prompt 1"))
                ),
            ),
        })
    );
    // and each thread stored its own state, under its own name
    for id in [&first_id, &second_id] {
        assert_eq!(
            stored(dir.path(), &format!("states/{id}.json")),
            json!({"next_transition": "use", "n": 3})
        );
    }
}

#[test]
fn the_messages_of_a_thread_are_its_context_structured() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), "var TRANSITIONS = {};");
    let store = ContextStore::open(dir.path()).expect("the store opens");
    let thread = thread();
    let id = thread.to_string();
    store.register(&thread).expect("the thread joins");
    let first = store.record(&thread, "first").expect("the first message");
    let second = store.record(&thread, "second").expect("the second message");
    // in the context's order, the full text
    let messages = store.messages_of(&id).expect("the messages");
    assert_eq!(
        messages,
        vec![
            (first.clone(), "first".to_string()),
            (second.clone(), "second".to_string()),
        ]
    );
    // a summary is what the thread sees: the summary in its place
    store
        .summarize(&id, &first, "the short")
        .expect("the summary is set");
    let messages = store.messages_of(&id).expect("the messages again");
    assert_eq!(
        messages,
        vec![
            (first.clone(), "the short".to_string()),
            (second.clone(), "second".to_string()),
        ]
    );
    // a deleted message is no longer seen
    store.delete(&id, &second).expect("the second is deleted");
    let messages = store.messages_of(&id).expect("the messages after");
    assert_eq!(messages, vec![(first.clone(), "the short".to_string())]);
    // an unknown thread is an error, as the context is
    assert!(store.messages_of("9").is_err());
}

#[test]
fn a_thread_runs_its_transitions_and_asks_the_llm_between_them() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), COUNTING);
    let thread = thread();
    let id = thread.to_string();
    let llm = Scripted::new(&["first", "second"]);

    let result = runner(dir.path(), llm.clone())
        .run(&thread, START_AT_ONE)
        .expect("the thread finishes");

    // the Result, read by name
    assert_eq!(
        json_of(&result),
        json!({
            "n": 3,
            "context": format!(
                "{}{}",
                block(&format!("{id}.1"), "first"),
                block(&format!("{id}.2"), "second")
            ),
        })
    );
    // the first prompt goes out over an empty context, the second over the first reply
    assert_eq!(
        llm.asked(),
        vec![
            "prompt 1".to_string(),
            format!("{}\n\nprompt 2", block(&format!("{id}.1"), "first")),
        ]
    );
}

#[test]
fn the_state_is_on_disk_before_the_thread_goes_on() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), COUNTING);
    let thread = thread();
    let llm = Arc::new(Watching {
        states: dir.path().join(RUNTIME_DIR).join(STATES),
        thread: thread.to_string(),
        seen: Mutex::new(Vec::new()),
    });

    let _result = runner(dir.path(), llm.clone())
        .run(&thread, START_AT_ONE)
        .expect("the thread finishes");

    // what was stored when each prompt was asked: the state each transition returned
    assert_eq!(
        llm.seen.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        vec![
            json!({"next_transition": "ask", "n": 2}),
            json!({"next_transition": "use", "n": 3}),
        ]
    );
}

const ONLY_USE: &str = "
var TRANSITIONS = {
  use: function (s) { return { ok: true, n: s.n }; }
};
";
const NAMELESS: &str = r#"{"next_transition":"nope","n":4}"#;
const NAMES_NO_SUCH_FUNCTION: &str =
    "The state names the transition \"nope\", and TRANSITIONS has no such function.";

#[test]
fn a_transition_the_code_does_not_have_sends_the_thread_to_recovery() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), ONLY_USE);
    let thread = thread();
    let id = thread.to_string();
    let llm = Scripted::new(&["Sure.\n```js\nstate.next_transition = 'use';\n```\nThat fixes it."]);

    let result = runner(dir.path(), llm.clone())
        .run(&thread, NAMELESS)
        .expect("the thread finishes after its recovery");

    assert_eq!(json_of(&result), json!({"ok": true, "n": 4}));
    // the LLM was asked once, with the fault in the context
    let asked = llm.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].contains(&format!("--- {id}.1 ---\nFAULT: {NAMES_NO_SUCH_FUNCTION}")),
        "{}",
        asked[0]
    );
    // and the fault and the reply both stayed in the thread's context
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert_eq!(
        context,
        format!(
            "{}{}",
            block(
                &format!("{id}.1"),
                &format!("FAULT: {NAMES_NO_SUCH_FUNCTION}")
            ),
            block(
                &format!("{id}.2"),
                "Sure.\n```js\nstate.next_transition = 'use';\n```\nThat fixes it."
            )
        )
    );
}

const FRAGILE: &str = "
var TRANSITIONS = {
  use: function (s) {
    if (s.broken) { return s.missing.value; }
    return { ok: true };
  }
};
";

#[test]
fn an_error_a_transition_threw_sends_the_thread_to_recovery() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), FRAGILE);
    let llm = Scripted::new(&["```js\nstate.broken = false;\n```"]);

    let result = runner(dir.path(), llm.clone())
        .run(&thread(), r#"{"next_transition":"use","broken":true}"#)
        .expect("the thread finishes after its recovery");

    assert_eq!(json_of(&result), json!({"ok": true}));
    let asked = llm.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].contains("FAULT: The transition threw: "),
        "{}",
        asked[0]
    );
}

// `ask` leaves a function on the state: not plain data. It moves the thread
// on to `use`, so the fault is the transition's, not a loop of them.
const NOT_PLAIN: &str = "
var TRANSITIONS = {
  ask: function (s) {
    s.next_transition = 'use';
    s.f = function () {};
    return ['the prompt', s];
  },
  use: function (s) { return { n: s.n }; }
};
";
const WAS_ASK: &str = "{\"next_transition\":\"use\",\"n\":1}";
const REPAIR: &str = "```js\ndelete state.f;\n```";

#[test]
fn a_state_that_is_not_plain_data_is_repaired_before_it_is_stored() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), NOT_PLAIN);
    let thread = thread();
    let id = thread.to_string();
    // `state.f = undefined` would not do: the property would stay, with a value
    // a JSON round trip drops (M6), and the check would keep failing
    let llm = Scripted::new(&[REPAIR, "the answer"]);

    let result = runner(dir.path(), llm.clone())
        .run(&thread, r#"{"next_transition":"ask","n":1}"#)
        .expect("the thread finishes after its recovery");

    assert_eq!(json_of(&result), json!({"n": 1}));
    // the recovery, then the ordinary prompt
    let asked = llm.asked();
    // the recovery is asked with the serialized object and the first mismatch,
    // in the design's format (2.8, 2.9)
    let fault = format!(
        "FAULT: the state does not survive being stored and restored. The line after this one names the first place where the restored object differs.\n.f: in original object <function> in restored object <missing>\nThe state, as it is now: {WAS_ASK}"
    );
    assert_eq!(asked.len(), TWICE);
    assert_eq!(
        asked[0],
        format!(
            "{}\n\n{}",
            block(&format!("{id}.1"), &fault),
            servyi_runtime::task::RECOVERY_REQUEST
        )
    );
    // the ordinary prompt then goes out over the context the recovery left
    assert_eq!(
        asked[1],
        format!(
            "{}{}\n\nthe prompt",
            block(&format!("{id}.1"), &fault),
            block(&format!("{id}.2"), REPAIR)
        )
    );
    // only plain data was stored
    assert_eq!(
        stored(dir.path(), &format!("states/{id}.json")),
        json_of(WAS_ASK)
    );
}

#[test]
fn a_repair_that_does_not_run_is_reported_and_the_fault_is_tried_again() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), ONLY_USE);
    let thread = thread();
    let id = thread.to_string();
    let llm = Scripted::new(&[
        "```js\nstate.next_transition = ;\n```",
        "```js\nstate.next_transition = 'use';\n```",
    ]);

    let result = runner(dir.path(), llm.clone())
        .recoveries(TWICE)
        .run(&thread, NAMELESS)
        .expect("the thread finishes after the second repair");

    assert_eq!(json_of(&result), json!({"ok": true, "n": 4}));
    assert_eq!(llm.asked().len(), TWICE);
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(
        context.contains("the repair the LLM sent did not run"),
        "{context}"
    );
}

#[test]
fn a_thread_whose_fault_stays_stops_instead_of_asking_forever() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), ONLY_USE);
    let llm = Scripted::new(&["I cannot help with that.", "Still cannot."]);

    let err = runner(dir.path(), llm.clone())
        .recoveries(TWICE)
        .run(&thread(), NAMELESS)
        .expect_err("the fault stays");

    assert!(err.contains(AFTER_EVERY_RECOVERY), "{err}");
    assert!(err.contains(NAMES_NO_SUCH_FUNCTION), "{err}");
    assert_eq!(llm.asked().len(), TWICE);
}

#[test]
fn a_thread_an_earlier_run_left_goes_on_from_its_stored_state() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let code = COUNTING.replace("var LIMIT = 2;", "var LIMIT = 3;");
    with_code(dir.path(), &code);
    let thread = thread();
    let id = thread.to_string();

    // the first run: one reply, then the provider fails
    let first = Scripted::new(&["first"]);
    let err = runner(dir.path(), first)
        .run(&thread, START_AT_ONE)
        .expect_err("the provider fails");
    assert!(err.contains(NO_REPLY), "{err}");
    assert_eq!(
        stored(dir.path(), &format!("states/{id}.json")),
        json!({"next_transition": "ask", "n": 3})
    );

    // the second run goes on from there; `initial` is not looked at
    let second = Scripted::new(&["second"]);
    let result = runner(dir.path(), second)
        .run(&thread, r#"{"next_transition":"use","n":0}"#)
        .expect("the thread finishes");
    assert_eq!(
        json_of(&result),
        json!({
            "n": 4,
            "context": format!(
                "{}{}",
                block(&format!("{id}.1"), "first"),
                block(&format!("{id}.2"), "second")
            ),
        })
    );
}

#[test]
fn a_state_with_quotes_breaks_and_far_characters_is_stored_and_restored_as_it_was() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(
        dir.path(),
        "var TRANSITIONS = { use: function (s) { return s; } };",
    );
    let thread = thread();
    let initial = r#" {
        "next_transition": "use",
        "text": "it's a \"quote\", a \\ backslash, a \n line break, a \t tab, a \u0001 control, a \u2028 separator, café 日本語 😀",
        "list": [1, "two", null, true]
    }"#;

    // twice: the second run starts from what the first one stored
    for _ in 0..TWICE {
        let result = runner(dir.path(), Scripted::new(&[]))
            .run(&thread, initial)
            .expect("the thread finishes");
        assert_eq!(json_of(&result), json_of(initial));
    }
}

#[test]
fn code_that_does_not_compile_is_an_error_not_a_run() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(
        dir.path(),
        "var TRANSITIONS = { use: function (s) { return `a template literal`; } };",
    );
    let llm = Scripted::new(&[]);

    let err = runner(dir.path(), llm.clone())
        .run(&thread(), r#"{"next_transition":"use"}"#)
        .expect_err("the code does not compile");

    assert!(err.contains("the code does not run"), "{err}");
    assert!(llm.asked().is_empty(), "nothing was asked");
}

#[test]
fn a_prompt_that_is_not_a_string_is_a_fault() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(
        dir.path(),
        "var TRANSITIONS = { ask: function (s) { return [42, s]; } };",
    );
    let llm = Scripted::new(&["There is nothing to run in this reply."]);

    let err = runner(dir.path(), llm.clone())
        .recoveries(1)
        .run(&thread(), r#"{"next_transition":"ask"}"#)
        .expect_err("the prompt is not a string, and nothing repaired it");

    assert!(
        err.contains("The transition returned a prompt that is not a string: 42"),
        "{err}"
    );
    assert_eq!(llm.asked().len(), 1);
}

/// The LLM of the recompile tests: its reply is `reply`, and its every
/// ask leaves `patch` in `agent/change.patch` — the design's shape of
/// Q26: something outside makes the patch, and the script calls
/// `recompile('change.patch')`. When `shared_by` drives share it, an ask
/// waits until each has asked once: every drive has then begun and read
/// the code it began with, so no drive's setup re-reads the file after
/// the first write — what a test asserts does not depend on when the
/// scheduler started each drive.
struct Rewriter {
    dir: PathBuf,
    reply: &'static str,
    patch: String,
    shared_by: usize,
    asked: Mutex<usize>,
    all_asked: Condvar,
}

/// Where the recompile tests keep the patch, under the agent's tree.
const PATCH_NAME: &str = "change.patch";

impl Rewriter {
    /// One drive's LLM: `shared_by` is one.
    fn one(dir: &Path, reply: &'static str, patch: String) -> Self {
        Self::shared(dir, reply, patch, ONE_DRIVE)
    }

    /// The LLM of `shared_by` drives: its first round answers no thread
    /// before each has asked once.
    fn shared(dir: &Path, reply: &'static str, patch: String, shared_by: usize) -> Self {
        Self {
            dir: dir.to_path_buf(),
            reply,
            patch,
            shared_by,
            asked: Mutex::new(ZERO_ASKS),
            all_asked: Condvar::new(),
        }
    }
}

/// How many drives an LLM that nobody shares waits for: itself.
const ONE_DRIVE: usize = 1;
/// Two drives sharing one LLM.
const TWO_DRIVES: usize = 2;
/// Three drives sharing one LLM.
const THREE_DRIVES: usize = 3;
/// How many asks have come before any.
const ZERO_ASKS: usize = 0;

impl Llm for Rewriter {
    fn ask(&self, _text: &str) -> Result<String, String> {
        {
            let mut asked = self
                .asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *asked += 1;
            if *asked >= self.shared_by {
                self.all_asked.notify_all();
            } else {
                while *asked < self.shared_by {
                    asked = self
                        .all_asked
                        .wait(asked)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
        std::fs::write(self.dir.join(RUNTIME_DIR).join(PATCH_NAME), &self.patch)
            .map_err(|e| e.to_string())?;
        Ok(self.reply.to_string())
    }
}

/// The LLM of the faulting-thread test: the first ask delivers the
/// patch, every ask answers with a reply that fixes nothing, and the
/// asks are kept — for the test to see which thread's recovery the
/// fault reached.
struct Deliverer {
    dir: PathBuf,
    patch: Mutex<String>,
    asked: Mutex<Vec<String>>,
}

impl Llm for Deliverer {
    fn ask(&self, text: &str) -> Result<String, String> {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(text.to_string());
        let mut patch = self
            .patch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !patch.is_empty() {
            std::fs::write(self.dir.join(RUNTIME_DIR).join(PATCH_NAME), patch.as_str())
                .map_err(|e| e.to_string())?;
            patch.clear();
        }
        Ok("here it is".to_string())
    }
}

/// An LLM whose reply is `reply` and whose every ask removes the patch
/// file: the recompile finds no patch to read.
struct Remover {
    dir: PathBuf,
    reply: &'static str,
}

impl Llm for Remover {
    fn ask(&self, _text: &str) -> Result<String, String> {
        let _ = std::fs::remove_file(self.dir.join(RUNTIME_DIR).join(PATCH_NAME));
        Ok(self.reply.to_string())
    }
}

/// Make the agent's directory a git repository with the code committed:
/// the recompile's patch applies against the committed code, and its
/// swap commits into the repository.
fn commit_code(dir: &Path) {
    let agent = dir.join(RUNTIME_DIR);
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=the test",
            "-c",
            "user.email=test@agent",
            "add",
            CODE,
        ],
        vec![
            "-c",
            "user.name=the test",
            "-c",
            "user.email=test@agent",
            "commit",
            "-q",
            "-m",
            "the first code",
            "--",
            CODE,
        ],
    ] {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&agent)
            .args(&args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {:?}: {}{}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// The patch that turns the committed code into `to`, as git itself
/// makes it — the diff of the two, with the file returned to the
/// committed code afterwards.
fn patch_from(dir: &Path, to: &str, subject: &str) -> String {
    let agent = dir.join(RUNTIME_DIR);
    std::fs::write(agent.join(CODE), to).expect("the new code is written");
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["-c", "user.name=the model", "-c", "user.email=model@agent"])
        .args(["commit", "-q", "-m", subject, "--", CODE])
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["format-patch", "-1", "--stdout"])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "format-patch failed");
    let reset = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["reset", "-q", "--hard", "HEAD~1"])
        .output()
        .expect("git runs");
    assert!(reset.status.success(), "git reset failed");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The patch as a bare diff — no mail headers, no author, no subject:
/// the ask's own check takes it (it applies), and the commit's `git am`
/// is what meets the shape.
fn raw_patch_from(dir: &Path, to: &str) -> String {
    let agent = dir.join(RUNTIME_DIR);
    std::fs::write(agent.join(CODE), to).expect("the new code is written");
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["diff"])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git diff failed");
    let reset = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["checkout", "--", CODE])
        .output()
        .expect("git runs");
    assert!(reset.status.success(), "git checkout failed");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The committer of the swap's commit — the patch carries its own author.
const COMMITTED_BY: &str = "servyi-runtime";
/// The author the test's patches carry: the model that made them.
const PATCH_AUTHOR: &str = "the model";

/// The last commit of the agent's repository: its author, its
/// committer, and its subject.
fn last_commit(dir: &Path) -> (String, String, String) {
    let agent = dir.join(RUNTIME_DIR);
    let read = |flag: &str| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&agent)
            .args(["log", "-1", &format!("--format={flag}")])
            .output()
            .expect("git runs");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    (read("%an"), read("%cn"), read("%s"))
}

/// How many commits the agent's repository has.
fn commit_count(dir: &Path) -> usize {
    let agent = dir.join(RUNTIME_DIR);
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["rev-list", "--count", "HEAD"])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git rev-list failed");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("a count")
}

/// The waiting code, for threads that share one engine: `ask` goes once
/// to the LLM and then to `swap`, which asks for the recompile and
/// answers its Result; `wait` asks and loops — a thread on it cannot
/// terminate before the code changes. The first round only asks — the
/// shared LLM answers no thread before every sharing drive has asked
/// once, and a drive parked at the recompile boundary before that would
/// wait for an asker that waits for it. After `GIVE_UP` rounds it gives
/// up and answers from the old code, so a recompile that never comes
/// fails the test instead of hanging it.
const WAITING: &str = "
var GIVE_UP = 10;
var FIRST_ROUND = 0;
var TRANSITIONS = {
  ask: function (s) { return ['new code, please', { next_transition: 'swap', n: s.n }]; },
  swap: function (s) { recompile('change.patch'); return { which: 'asked and done' }; },
  wait: function (s) {
    if (s.n >= GIVE_UP) { return { which: 'the old code' }; }
    if (s.n > FIRST_ROUND) { recompile('change.patch'); }
    return ['new code, please', { next_transition: 'wait', n: s.n + 1 }];
  }
};
";
/// The changed code: the transition the waiting code loops on becomes
/// the Result.
const CHANGED: &str = "
var NEW_THING = 'the new code';
var TRANSITIONS = {
  wait: function (s) { return { which: NEW_THING }; }
};
";
const STARTS_WAITING: &str = r#"{"next_transition":"wait","n":0}"#;
const STARTS_ASKING: &str = r#"{"next_transition":"ask","n":0}"#;

#[test]
fn a_thread_that_asks_for_a_recompile_runs_the_new_code() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let thread = thread();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes");

    // the swap happened at the boundary after the transition that asked:
    // the next lookup found the new code's `wait` (I9)
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    // and the patch was applied as its own commit: its author, its
    // subject, committed by servyi-runtime — the optional message
    // argument is gone, for the patch carries the message
    assert_eq!(
        last_commit(dir.path()),
        (
            PATCH_AUTHOR.to_string(),
            COMMITTED_BY.to_string(),
            "the model's new code".to_string()
        )
    );
    // the applied code is what runs: a fresh drive reads it from the file
    let code = std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE))
        .expect("the code is there");
    assert_eq!(code, CHANGED);
}

#[test]
fn a_code_that_does_not_compile_is_reported_and_the_old_one_runs() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    // a template literal: the engine's front end refuses it (M7)
    let patch = patch_from(
        dir.path(),
        "var TRANSITIONS = { use: function (s) { return `a template literal`; } };",
        "the model's broken code",
    );
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    // nothing was committed: the old `wait` ran — a patched code that
    // does not compile leaves it in place (2.7)
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        WAITING
    );
    // and the failure went into the asking thread's context
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the code does not compile"), "{context}");
}

#[test]
fn a_patch_that_does_not_apply_is_shared_and_rejected() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    // the patch is made against the committed code — and then the code
    // moves on, so the patch no longer applies: the version check
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    std::fs::write(
        dir.path().join(RUNTIME_DIR).join(CODE),
        format!("// moved on\n{WAITING}"),
    )
    .expect("the code moves");
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the moved-on code");

    // the ask was rejected: the thread ran the code as it is
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    // and git's message was shared with the asking thread
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the patch does not apply"), "{context}");
}

#[test]
fn a_recompile_while_one_is_in_progress_is_rejected() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let first = thread();
    let second = thread();
    let first_id = first.to_string();
    let second_id = second.to_string();
    let llm = Arc::new(Rewriter::shared(
        dir.path(),
        "here it is",
        patch,
        TWO_DRIVES,
    ));

    // both threads ask for the recompile: the first ask wins, the second
    // is refused — whichever order they come in — and the refusal names
    // the code change already in progress
    let runner = runner(dir.path(), llm);
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&first, STARTS_WAITING));
        let two = scope.spawn(|| runner.run(&second, STARTS_WAITING));
        (
            one.join().expect("the first thread's run"),
            two.join().expect("the second thread's run"),
        )
    });

    for result in [a, b] {
        assert_eq!(
            json_of(&result.expect("the thread finishes"))["which"],
            json!("the new code")
        );
    }
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let mut refusals = 0;
    for id in [&first_id, &second_id] {
        let context = store.current_context(id).expect("the view is there");
        if context.contains("a code change is already in progress") {
            refusals += 1;
        }
    }
    assert_eq!(refusals, 1, "exactly one ask is refused");
}

#[test]
fn two_threads_loop_until_the_recompile_changes_the_code_for_both() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let first = thread();
    let second = thread();
    let llm = Arc::new(Rewriter::shared(
        dir.path(),
        "here it is",
        patch,
        TWO_DRIVES,
    ));

    // deterministic by construction, not by the scheduler's grace: the
    // shared LLM answers no thread before both have asked once — every
    // drive has begun and read the code it began with — and a thread on
    // the waiting code cannot terminate before the code changes. Both
    // Results can only come from the new code, whatever the interleaving
    let runner = runner(dir.path(), llm);
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&first, STARTS_WAITING));
        let two = scope.spawn(|| runner.run(&second, STARTS_WAITING));
        (
            one.join().expect("the first thread's run"),
            two.join().expect("the second thread's run"),
        )
    });

    for result in [a, b] {
        assert_eq!(
            json_of(&result.expect("the thread finishes"))["which"],
            json!("the new code")
        );
    }
}

#[test]
fn three_threads_loop_until_the_recompile_changes_the_code_for_all() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let first = thread();
    let second = thread();
    let third = thread();
    let llm = Arc::new(Rewriter::shared(
        dir.path(),
        "here it is",
        patch,
        THREE_DRIVES,
    ));

    // the drives stand at the boundary as they come to it; the last of
    // the three replaces the code, and all three can only leave with the
    // new one — a thread on the waiting code cannot terminate before it
    let runner = runner(dir.path(), llm);
    let results = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&first, STARTS_WAITING));
        let two = scope.spawn(|| runner.run(&second, STARTS_WAITING));
        let three = scope.spawn(|| runner.run(&third, STARTS_WAITING));
        [one, two, three].map(|spawned| spawned.join().expect("the thread's run"))
    });

    for result in results {
        assert_eq!(
            json_of(&result.expect("the thread finishes"))["which"],
            json!("the new code")
        );
    }
}

#[test]
fn the_drive_that_asked_finishes_after_the_swap_it_asked_for() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let asker = thread();
    let waiter = thread();
    let llm = Arc::new(Rewriter::shared(
        dir.path(),
        "here it is",
        patch,
        TWO_DRIVES,
    ));

    // the asker reaches its own Result in the transition that asks; the
    // waiter, on the waiting code, cannot finish before the code changes —
    // so the asker's boundary holds it until the swap is served, and its
    // answer stands on either side of it
    let runner = runner(dir.path(), llm);
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&asker, STARTS_ASKING));
        let two = scope.spawn(|| runner.run(&waiter, STARTS_WAITING));
        (
            one.join().expect("the asker's run"),
            two.join().expect("the waiter's run"),
        )
    });

    assert_eq!(
        json_of(&a.expect("the asker finishes"))["which"],
        json!("asked and done")
    );
    assert_eq!(
        json_of(&b.expect("the waiter finishes"))["which"],
        json!("the new code")
    );
}

#[test]
fn a_patch_whose_code_throws_when_run_keeps_its_commit_and_reports() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // the waiting code with a top-level const: the first evaluation
    // takes it; the patch changes the code but keeps the const, so the
    // second evaluation collides with its own earlier declaration (M7,
    // M38) — the patched code compiles and throws when it runs: the
    // compile gates the commit, and what compiles is committed — the
    // throw afterwards is the fixing loop's, not the swap's
    let waiting = format!("const MARK = 'the first evaluation';\n{WAITING}");
    with_code(dir.path(), &waiting);
    commit_code(dir.path());
    let changed = "const MARK = 'the first evaluation';\nvar NEW_THING = 'the new code';\nvar TRANSITIONS = {\n  wait: function (s) { return { which: NEW_THING }; }\n};";
    let patch = patch_from(dir.path(), changed, "the model's new code");
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    // the asking drive's own Result stands, on either side of the swap
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    // the code compiled, so it is committed and it stays: no automated
    // rollback after the commit — a throw at run is a fault for the
    // normal fixing loop, reported to the asking thread (ruled
    // 2026-12-20)
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        changed
    );
    assert_eq!(commit_count(dir.path()), TWICE);
    assert_eq!(
        last_commit(dir.path()),
        (
            PATCH_AUTHOR.to_string(),
            COMMITTED_BY.to_string(),
            "the model's new code".to_string()
        )
    );
    // and the failure went into the asking thread's context
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the new code does not run"), "{context}");
}

#[test]
fn a_throw_mid_evaluation_leaves_the_running_code_the_committed_new_one() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // the waiting code with a swap that continues to `wait`: the next
    // lookup after the boundary is what says which code is running
    let waiting = "var TRANSITIONS = {\n  ask: function (s) { return ['new code, please', { next_transition: 'swap', n: s.n }]; },\n  swap: function (s) { recompile('change.patch'); return ['next, please', { next_transition: 'wait', n: s.n }]; },\n  wait: function (s) { return { which: 'the old code', n: s.n }; }\n};";
    with_code(dir.path(), waiting);
    commit_code(dir.path());
    // the patched code re-declares TRANSITIONS and then throws
    // mid-evaluation: its effects, as far as the throw got, are in the
    // globals — and the commit stands, so the script of the agent is
    // the new one too: the running code and the script agree, and the
    // throw is a fault for the normal fixing loop
    let changed = "var TRANSITIONS = {\n  wait: function (s) { return { which: 'THE NEW CODE' }; }\n};\nthrow new Error('mid-evaluation');";
    let patch = patch_from(dir.path(), changed, "the model's new code");
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    // the running code is the new script's, and the script of the agent
    // is the new one too: the commit stands, and they agree — what
    // disagrees is left for the normal fixing loop
    assert_eq!(json_of(&result)["which"], json!("THE NEW CODE"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        changed
    );
    assert_eq!(commit_count(dir.path()), TWICE);
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the new code does not run"), "{context}");
}

#[test]
fn the_thread_that_faults_in_the_new_code_fixes_it_not_the_asker() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // the waiting code with the asking left to the asker alone: the
    // waiter loops without asking for a recompile of its own, so the
    // one ask is the asker's. Its give-up budget is generous — ten
    // thousand ask-and-record rounds, not ten: the asker's request
    // can be starved for seconds on a loaded two-core runner (the
    // git subprocesses of the asker's round against the waiter's fast
    // engine rounds — the flake, reproduced by a two-second
    // recompile), but not for ten thousand rounds that each write the
    // context to disk
    let waiting = "var GIVE_UP = 10000;\nvar TRANSITIONS = {\n  ask: function (s) { return ['new code, please', { next_transition: 'swap', n: s.n }]; },\n  swap: function (s) { recompile('change.patch'); return { which: 'asked and done' }; },\n  wait: function (s) {\n    if (s.n >= GIVE_UP) { return { which: 'the old code' }; }\n    return ['new code, please', { next_transition: 'wait', n: s.n + 1 }];\n  }\n};";
    with_code(dir.path(), waiting);
    commit_code(dir.path());
    // the new code commits cleanly — its top level is fine — but the
    // `wait` it declares throws when a thread calls it: that thread's
    // own recovery is the one asked with the fault, not the asker's,
    // for the asker has already finished its run with its own Result.
    // The fixing is the faulting thread's (2.9); the asker is done
    let changed = "var TRANSITIONS = {\n  wait: function (s) { throw new Error('the new code is broken'); }\n};";
    let patch = patch_from(dir.path(), changed, "the model's new code");
    let asker = thread();
    let faulting = thread();
    let asker_id = asker.to_string();
    let faulting_id = faulting.to_string();
    let llm = Arc::new(Deliverer {
        dir: dir.path().to_path_buf(),
        patch: Mutex::new(patch),
        asked: Mutex::new(Vec::new()),
    });

    // deterministic by construction: a thread on the waiting code
    // cannot terminate before the code changes, and the asker's own
    // Result can only stand on either side of the swap
    let runner = runner(dir.path(), llm.clone());
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| runner.run(&asker, STARTS_ASKING));
        let two = scope.spawn(|| runner.run(&faulting, STARTS_WAITING));
        (
            one.join().expect("the asker's run"),
            two.join().expect("the faulting thread's run"),
        )
    });

    // the asker finished its own run, its Result standing
    assert_eq!(
        json_of(&a.expect("the asker finishes"))["which"],
        json!("asked and done")
    );
    // the faulting thread went through its own recovery with the fault
    // — no fix came in the replies — and stopped, after every recovery
    let err = b.expect_err("the fault stays");
    assert!(err.contains(AFTER_EVERY_RECOVERY), "{err}");
    assert!(err.contains("the new code is broken"), "{err}");
    // the fault reached the faulting thread's recovery: the LLM was
    // asked with the fault in that thread's context
    let asked = llm
        .asked
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        asked
            .iter()
            .any(|ask| ask.contains("the new code is broken")),
        "the faulting thread's recovery is asked with the fault"
    );
    // the asker's context carries no fault at all: the fixing never
    // reached it, it was the faulting thread's to do
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let asker_context = store.current_context(&asker_id).expect("the view is there");
    assert!(
        !asker_context.contains("the new code is broken"),
        "{asker_context}"
    );
    // and the faulting thread's context carries its own fault
    let faulting_context = store
        .current_context(&faulting_id)
        .expect("the view is there");
    assert!(
        faulting_context.contains("the new code is broken"),
        "{faulting_context}"
    );
}

#[test]
fn a_stray_write_to_the_code_is_wiped_by_the_swap() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // the agent's own path, for the script's write
    let agent = dir.path().join(RUNTIME_DIR);
    // the loop whose `stray` transition writes a stray line into the
    // code itself — a bare write, never loaded and never trusted (2.7)
    // — before asking for the recompile; the changed code's `wait`
    // says whether the stray's variable ever ran
    let waiting = format!(
        "var TRANSITIONS = {{\n  stray: function (s) {{ var code = fs.readFileSync({path:?}, 'utf8'); fs.writeFileSync({path:?}, code + '\\nvar STRAY = 1;'); return ['new code, please', {{ next_transition: 'swap', n: s.n }}]; }},\n  swap: function (s) {{ recompile('change.patch'); return ['next, please', {{ next_transition: 'wait', n: s.n }}]; }},\n  wait: function (s) {{ return {{ which: typeof STRAY === 'number' ? 'the stray ran' : 'clean' }}; }}\n}};",
        path = agent.join(CODE),
    );
    with_code(dir.path(), &waiting);
    commit_code(dir.path());
    let changed = "var TRANSITIONS = {\n  wait: function (s) { return { which: typeof STRAY === 'number' ? 'the stray ran' : 'clean' }; }\n};";
    let patch = patch_from(dir.path(), changed, "the model's new code");
    let thread = thread();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, r#"{"next_transition":"stray","n":0}"#)
    .expect("the thread finishes");

    // the stray never ran: the swap wiped the bare write before the
    // patch was applied, so what was compiled — and committed — is the
    // clean new code
    assert_eq!(json_of(&result)["which"], json!("clean"));
    // and the file holds the new code, no stray in it
    assert_eq!(read(&agent.join(CODE)), changed);
    assert_eq!(commit_count(dir.path()), TWICE);
    assert_eq!(
        last_commit(dir.path()),
        (
            PATCH_AUTHOR.to_string(),
            COMMITTED_BY.to_string(),
            "the model's new code".to_string()
        )
    );
}

#[test]
fn the_swap_resets_only_the_code_not_the_rest_of_the_tree() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join(RUNTIME_DIR);
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    // a second tracked file, with an uncommitted change of its own: the
    // states will live in the repository too (2.10, #17), and their
    // uncommitted writes are not the swap's to touch — only the code
    // file is (ruled 2026-12-20)
    let beside = agent.join("beside.md");
    std::fs::write(&beside, "the committed text").expect("the file is written");
    for args in [
        vec![
            "-c",
            "user.name=the test",
            "-c",
            "user.email=test@agent",
            "add",
            "beside.md",
        ],
        vec![
            "-c",
            "user.name=the test",
            "-c",
            "user.email=test@agent",
            "commit",
            "-q",
            "-m",
            "the file beside the code",
            "--",
            "beside.md",
        ],
    ] {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&agent)
            .args(&args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // the patch first — its making resets the tree — and the
    // uncommitted change last, so the swap is what meets it
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    std::fs::write(&beside, "the uncommitted text").expect("the change is written");
    let thread = thread();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes");

    // the swap happened: the new code is the code
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    assert_eq!(read(&agent.join(CODE)), CHANGED);
    // and the file beside kept its uncommitted change: the swap resets
    // the code alone, never the tree
    assert_eq!(read(&beside), "the uncommitted text");
}

#[test]
fn the_bad_asks_are_refused_with_their_own_words() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // a code whose one transition makes the three bad asks: a patch
    // named as an absolute path, one named outside the agent's tree,
    // and no patch at all — each refused before anything is asked of
    // the barrier, in its own words, the run going on
    let code = "var TRANSITIONS = {\n  bad: function (s) { recompile('/an/absolute/path'); recompile('../outside.patch'); recompile(); return { which: 'refused and done' }; }\n};";
    with_code(dir.path(), code);
    let thread = thread();
    let id = thread.to_string();

    let result = runner(dir.path(), Scripted::new(&[]))
        .run(&thread, r#"{"next_transition":"bad"}"#)
        .expect("the thread finishes");

    assert_eq!(json_of(&result)["which"], json!("refused and done"));
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(
        context.contains("the patch is named as an absolute path"),
        "{context}"
    );
    assert!(
        context.contains("the patch is named outside the agent's tree"),
        "{context}"
    );
    assert!(
        context.contains("recompile: the patch is missing"),
        "{context}"
    );
}

#[test]
fn a_patch_corrupted_after_the_ask_is_reported_and_the_old_one_runs() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join(RUNTIME_DIR);
    // the ask's own check passes on the real patch; the asking
    // transition then corrupts the patch file before the boundary — the
    // swap's own application is the check that meets the corruption,
    // and its failure is the asking thread's to read, the old code
    // running on
    let waiting = format!(
        "var TRANSITIONS = {{\n  ask: function (s) {{ return ['new code, please', {{ next_transition: 'swap', n: s.n }}]; }},\n  swap: function (s) {{ recompile('change.patch'); fs.writeFileSync({path:?}, 'corrupted'); return {{ which: 'asked and done' }}; }},\n  wait: function (s) {{ return {{ which: 'the old code', n: s.n }}; }}\n}};",
        path = agent.join(PATCH_NAME),
    );
    with_code(dir.path(), &waiting);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    // the asking drive's own Result stands, on either side of the swap
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    // nothing was applied: the old script is the code, one commit
    assert_eq!(read(&agent.join(CODE)), waiting);
    assert_eq!(commit_count(dir.path()), 1);
    // and the failure went into the asking thread's context
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    // git's own message for the corrupted patch, as the swap shares it
    assert!(context.contains("No valid patches in input"), "{context}");
}

#[test]
fn a_bare_diff_is_taken_by_the_ask_and_refused_by_the_commit() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    // a patch with no mail headers — a bare diff: the ask's own check
    // applies it, so the ask is taken; the commit is `git am`, and am
    // is what meets the shape. The old code stands, nothing committed,
    // git's own message the asking thread's to read (measured)
    let patch = raw_patch_from(dir.path(), CHANGED);
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch)),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    // the asking drive's own Result stands, on either side of the swap
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    // the try was undone before the commit that failed: the old script
    // is the code, nothing committed
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        WAITING
    );
    assert_eq!(commit_count(dir.path()), 1);
    // and git's message for the shape went into the asking thread's
    // context
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(
        context.contains("Patch format detection failed"),
        "{context}"
    );
}

#[test]
fn a_patch_in_a_subdirectory_is_swapped_like_one_at_the_root() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join(RUNTIME_DIR);
    // where a patch is stored is not where it applies: the swap works
    // on the agent's root, whatever directory the patch is named under
    let waiting = WAITING.replace(
        "recompile('change.patch')",
        "recompile('patches/change.patch')",
    );
    with_code(dir.path(), &waiting);
    commit_code(dir.path());
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    std::fs::create_dir_all(agent.join("patches")).expect("the directory is made");
    std::fs::write(agent.join("patches/change.patch"), &patch).expect("the patch is placed");
    let thread = thread();

    let result = runner(dir.path(), Scripted::new(&["here it is"]))
        .run(&thread, STARTS_ASKING)
        .expect("the thread finishes");

    // the swap happened exactly as for a patch at the root: the new
    // code is the code, committed
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    assert_eq!(read(&agent.join(CODE)), CHANGED);
    assert_eq!(commit_count(dir.path()), TWICE);
}

#[test]
fn a_patch_that_cannot_be_read_is_reported_and_the_old_one_runs() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    with_code(dir.path(), WAITING);
    commit_code(dir.path());
    // the patch exists, so what the test removes is a real one
    let patch = patch_from(dir.path(), CHANGED, "the model's new code");
    std::fs::write(dir.path().join(RUNTIME_DIR).join(PATCH_NAME), &patch)
        .expect("the patch is written");
    let thread = thread();
    let id = thread.to_string();
    let llm = Remover {
        dir: dir.path().to_path_buf(),
        reply: "here it is",
    };

    let result = runner(dir.path(), Arc::new(llm))
        .run(&thread, STARTS_ASKING)
        .expect("the thread finishes on the old code");

    // the ask was rejected: the thread ran the code as it is
    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        WAITING
    );
    // and git's message for the missing patch was shared with the asker
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the patch does not apply"), "{context}");
}

#[test]
fn an_agent_without_a_repository_is_reported_and_the_old_one_runs() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // no commit_code: the agent's directory is not a git repository —
    // until the binary ensures it is (#27), the swap is an error to the
    // asking thread, not a silent skip
    with_code(dir.path(), WAITING);
    let patch = "
--- a/code.ts
+++ b/code.ts
@@ -1 +1 @@
-
+var NEW_THING = 'the new code';
";
    let thread = thread();
    let id = thread.to_string();

    let result = runner(
        dir.path(),
        Arc::new(Rewriter::one(dir.path(), "here it is", patch.to_string())),
    )
    .run(&thread, STARTS_ASKING)
    .expect("the thread finishes on the old code");

    assert_eq!(json_of(&result)["which"], json!("asked and done"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(RUNTIME_DIR).join(CODE)).expect("the code"),
        WAITING
    );
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    assert!(context.contains("the patch does not apply"), "{context}");
}
