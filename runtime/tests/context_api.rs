//! The context store through the engine: the functions the script sees
//! (`docs/design.md`, 2.6) and the files they write (2.10).
//
// The script sources, ids and expected texts below are test data; they are
// the one class the inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::path::Path;
use std::sync::Arc;

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::{Engine, Session};

/// The global a script leaves a result in for the host to read by name.
const RESULT_SLOT: &str = "out";
/// What a script answers when a check holds.
const YES: i64 = 1;

fn engine_on(dir: &Path) -> Engine {
    let store = ContextStore::open(dir).expect("the store opens");
    Engine::new(Arc::new(store)).expect("the engine starts")
}

/// A file under the runtime directory, or the empty string when there is none.
fn written(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(servyi_runtime::context::RUNTIME_DIR).join(name))
        .unwrap_or_default()
}

/// A thread joined under a fresh context id; its dotted name comes back too.
fn join(engine: &Engine) -> (Session, String) {
    let ctx = ContextId::root().new_child();
    let name = ctx.to_string();
    let session = engine.attach(ctx).expect("the thread joins");
    (session, name)
}

/// What the script left in the global `out`, as text.
fn out(session: &mut Session) -> Option<String> {
    session
        .global_text(RESULT_SLOT)
        .expect("the host reads the property")
}

/// Run `expression` in the script and bring its text out through the global
/// `out`. A string leaves the script only by name: the host reads a property,
/// never the value word `eval` returns (2.3).
fn expression_text(session: &mut Session, expression: &str) -> Option<String> {
    session
        .eval(&format!("globalThis.{RESULT_SLOT} = {expression}; 1"))
        .expect("the script runs");
    out(session)
}

/// The answer of a check the script evaluates: 1 when it holds.
fn answer(session: &mut Session, check: &str) -> i64 {
    session
        .eval_number(&format!("({check}) ? 1 : 0"))
        .expect("the script runs")
        .expect("the check answers a small integer")
}

#[test]
fn record_returns_the_message_id_and_writes_the_message_down() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, thread) = join(&engine);

    // the message is a child of the calling thread
    let message = expression_text(&mut session, "record('external result')")
        .expect("record returns a string");
    assert_eq!(message, format!("{thread}.1"));
    let seen = answer(
        &mut session,
        &format!("get_content('{message}') === 'external result'"),
    );
    assert_eq!(seen, YES);

    assert_eq!(
        written(dir.path(), &format!("memory/{message}.txt")),
        "external result"
    );
    assert_eq!(
        written(dir.path(), &format!("states/{thread}.ctx")),
        format!("[[\"{message}\",null]]\n")
    );
    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );
}

#[test]
fn the_calling_thread_sees_its_own_messages_in_the_order_it_recorded_them() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, thread) = join(&engine);

    session
        .eval("record('the first'); record('the second');")
        .expect("the script runs");

    let context = expression_text(&mut session, &format!("get_current_context('{thread}')"))
        .expect("the context is a string");
    assert_eq!(
        context,
        format!("--- {thread}.1 ---\nthe first\n--- {thread}.2 ---\nthe second\n")
    );
}

#[test]
fn a_thread_sees_what_its_view_says() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut first, _first_thread) = join(&engine);
    let (mut second, second_thread) = join(&engine);
    let (mut third, third_thread) = join(&engine);

    let message =
        expression_text(&mut first, "record('a long text')").expect("record returns a string");

    // a message the other thread never received is not visible to it
    let nothing = answer(
        &mut second,
        &format!("get_current_context('{second_thread}') === ''"),
    );
    assert_eq!(nothing, YES);

    // send: in full, with no summary
    first
        .eval(&format!("send('{message}', '{second_thread}');"))
        .expect("the script runs");
    assert_eq!(
        written(dir.path(), &format!("states/{second_thread}.ctx")),
        format!("[[\"{message}\",null]]\n")
    );
    let context = expression_text(
        &mut second,
        &format!("get_current_context('{second_thread}')"),
    )
    .expect("the context is a string");
    assert_eq!(context, format!("--- {message} ---\na long text\n"));

    // summarize: the summary in place of the full text
    second
        .eval(&format!("summarize('{message}', 'short');"))
        .expect("the script runs");
    assert_eq!(
        written(dir.path(), &format!("states/{second_thread}.ctx")),
        format!("[[\"{message}\",\"short\"]]\n")
    );
    let context = expression_text(
        &mut second,
        &format!("get_current_context('{second_thread}')"),
    )
    .expect("the context is a string");
    assert_eq!(context, format!("--- {message} (summary) ---\nshort\n"));

    // send again, to a third thread, with a summary
    first
        .eval(&format!(
            "send('{message}', '{third_thread}', 'as a summary');"
        ))
        .expect("the script runs");
    assert_eq!(
        written(dir.path(), &format!("states/{third_thread}.ctx")),
        format!("[[\"{message}\",\"as a summary\"]]\n")
    );
    let in_brief = expression_text(
        &mut third,
        &format!("get_current_context('{third_thread}')"),
    )
    .expect("the context is a string");
    assert_eq!(
        in_brief,
        format!("--- {message} (summary) ---\nas a summary\n")
    );

    // unfold: the full text again
    second
        .eval(&format!("unfold('{message}');"))
        .expect("the script runs");
    assert_eq!(
        written(dir.path(), &format!("states/{second_thread}.ctx")),
        format!("[[\"{message}\",null]]\n")
    );

    // forget: no longer visible
    second
        .eval(&format!("forget('{message}');"))
        .expect("the script runs");
    assert_eq!(
        written(dir.path(), &format!("states/{second_thread}.ctx")),
        "[]\n"
    );
    let gone = answer(
        &mut second,
        &format!("get_current_context('{second_thread}') === ''"),
    );
    assert_eq!(gone, YES);

    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );
}

#[test]
fn what_is_written_is_read_back_by_the_next_run() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().to_path_buf();
    let (message, second_thread) = {
        let engine = engine_on(&path);
        let (mut first, _first_thread) = join(&engine);
        let (_second, second_thread) = join(&engine);
        let message =
            expression_text(&mut first, "record('kept')").expect("record returns a string");
        first
            .eval(&format!(
                "send('{message}', '{second_thread}', 'in brief');"
            ))
            .expect("the script runs");
        (message, second_thread)
    };

    let reopened = ContextStore::open(&path).expect("the store opens again");
    assert_eq!(reopened.content(&message).as_deref(), Some("kept"));
    assert_eq!(
        reopened
            .current_context(&second_thread)
            .expect("the view is there"),
        format!("--- {message} (summary) ---\nin brief\n")
    );
}

#[test]
fn only_a_string_leaves_the_script_as_text() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, _thread) = join(&engine);

    // a global that was never set, and globals that are not strings
    assert_eq!(session.global_text("never_set").expect("read"), None);
    session
        .eval("globalThis.count = 42; globalThis.nothing = null; 1")
        .expect("the script runs");
    assert_eq!(session.global_text("count").expect("read"), None);
    assert_eq!(session.global_text("nothing").expect("read"), None);

    // an empty string is a string
    assert_eq!(expression_text(&mut session, "''"), Some(String::new()));
}

#[test]
fn text_outside_latin1_is_kept_as_it_was_recorded() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, _thread) = join(&engine);

    let kept = "café 日本語 😀 and 'quotes'";
    session
        // a double-quoted script string: the text holds single quotes
        .eval(&format!("globalThis.{RESULT_SLOT} = record(\"{kept}\"); 1"))
        .expect("the script runs");
    let message = out(&mut session).expect("record returns its id as a string");
    assert_eq!(
        expression_text(&mut session, &format!("get_content('{message}')")).as_deref(),
        Some("café 日本語 😀 and 'quotes'")
    );
    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );
}

#[test]
fn a_summary_may_contain_a_line_break() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().to_path_buf();
    let (thread, message) = {
        let engine = engine_on(&path);
        let (mut session, thread) = join(&engine);
        session
            .eval("globalThis.out = record('the long text'); 1")
            .expect("the script runs");
        let message = out(&mut session).expect("record returns its id as a string");
        // `\\n` in this source is `\n` in the script: a line break
        session
            .eval(&format!("summarize('{message}', 'line one\\nline two'); 1"))
            .expect("the script runs");
        assert!(
            engine.drain_failures().is_empty(),
            "{:?}",
            engine.drain_failures()
        );
        (thread, message)
    };

    // the file holds the whole summary, escapes and all
    assert_eq!(
        written(&path, &format!("states/{thread}.ctx")),
        format!("[[\"{message}\",\"line one\\nline two\"]]\n")
    );
    // and the next run reads back what this run wrote
    let reopened = ContextStore::open(&path).expect("the store opens again");
    assert_eq!(
        reopened
            .current_context(&thread)
            .expect("the view is there"),
        format!("--- {message} (summary) ---\nline one\nline two\n")
    );
}

#[test]
fn an_unknown_message_or_thread_is_reported_to_the_host() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, thread) = join(&engine);

    // an unknown message is not an error to the script: it gets `undefined`
    let unknown = answer(&mut session, "get_content('0.0.0') === undefined");
    assert_eq!(unknown, YES);
    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );

    // what cannot be done is reported to the host, one line per attempt
    session
        .eval("send('0.0.0', '1');")
        .expect("the script runs");
    session
        .eval("get_current_context('9.9.9');")
        .expect("the script runs");
    let failures = engine.drain_failures();
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert!(failures[0].contains("0.0.0"), "{failures:?}");
    assert!(failures[1].contains("9.9.9"), "{failures:?}");
    assert!(
        engine.drain_failures().is_empty(),
        "the failures are drained"
    );
    let _ = thread;
}

#[test]
fn the_view_functions_of_a_message_the_store_does_not_hold_are_reported() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, thread) = join(&engine);

    // `send` of an unknown message was already reported; `summarize`,
    // `forget` and `unfold` are too: none of them may act on — or invent —
    // a message the store does not hold
    session
        .eval("summarize('0.0.0', 'a summary of nothing'); forget('0.0.0'); unfold('0.0.0');")
        .expect("the script runs");
    let failures = engine.drain_failures();
    assert_eq!(failures.len(), 3, "{failures:?}");
    for failure in &failures {
        assert!(failure.contains("no such message: `0.0.0`"), "{failure}");
    }

    // no block was invented: the thread's context is empty
    let reopened = ContextStore::open(dir.path()).expect("the store opens again");
    assert_eq!(
        reopened
            .current_context(&thread)
            .expect("the view is there"),
        ""
    );
}

#[test]
fn a_view_that_names_a_message_the_store_does_not_hold_makes_no_block() {
    // a view file of an earlier run can name a message whose memory file
    // is gone: the context ignores the one, and keeps the other
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join(servyi_runtime::context::RUNTIME_DIR);
    let states = agent.join(servyi_runtime::context::STATES_DIR);
    let memory = agent.join(servyi_runtime::context::MEMORY_DIR);
    std::fs::create_dir_all(&states).expect("the states directory");
    std::fs::create_dir_all(&memory).expect("the memory directory");
    std::fs::write(
        states.join("1.5.ctx"),
        "[[\"1.5.8\",null],[\"1.5.9\",null]]\n",
    )
    .expect("the view is written");
    std::fs::write(memory.join("1.5.8.txt"), "the kept text").expect("the memory is written");

    let reopened = ContextStore::open(dir.path()).expect("the store opens again");
    assert_eq!(
        reopened.current_context("1.5").expect("the view is there"),
        "--- 1.5.8 ---\nthe kept text\n"
    );
}

#[test]
fn a_thread_asks_for_its_own_context_and_id() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    // names of more than one number: an engine id is one bare number, and
    // the id the script sees must be the thread's name, not the engine's
    // number
    let (mut first, first_thread) = (
        engine
            .attach(ContextId::from_name("7.1").expect("dotted numbers"))
            .expect("the thread joins"),
        "7.1".to_string(),
    );
    let (mut second, second_thread) = (
        engine
            .attach(ContextId::from_name("7.2").expect("dotted numbers"))
            .expect("the thread joins"),
        "7.2".to_string(),
    );

    first.eval("record('one');").expect("the script runs");
    second.eval("record('two');").expect("the script runs");

    // no argument: the calling thread's own context, and its id
    let own_first =
        expression_text(&mut first, "get_current_context()").expect("the context is a string");
    assert_eq!(own_first, format!("--- {first_thread}.1 ---\none\n"));
    let own_second =
        expression_text(&mut second, "get_current_context()").expect("the context is a string");
    assert_eq!(own_second, format!("--- {second_thread}.1 ---\ntwo\n"));

    let id_first = expression_text(&mut first, "context_id()").expect("the id is a string");
    assert_eq!(id_first, first_thread);
    let id_second = expression_text(&mut second, "context_id()").expect("the id is a string");
    assert_eq!(id_second, second_thread);

    // the explicit form still names a thread
    let named = expression_text(
        &mut second,
        &format!("get_current_context('{first_thread}')"),
    )
    .expect("the context is a string");
    assert_eq!(named, own_first);
    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );
}

#[test]
fn the_engine_s_tools_are_not_the_script_s() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let (mut session, _thread) = join(&engine);

    // The engine puts `KetteTools` on the global object, and its `evalFile`
    // reads a file of the host's for whoever calls it, outside any root (M21)
    let tools = expression_text(&mut session, "typeof KetteTools").expect("a string");
    assert_eq!(tools, "undefined");
    assert!(
        engine.drain_failures().is_empty(),
        "{:?}",
        engine.drain_failures()
    );

    // What the script keeps: a string runs inside the VM, and JSON
    let kept = answer(
        &mut session,
        "eval('40 + 2') === 42 && JSON.stringify({ a: [1, 2] }) === '{\"a\":[1,2]}'",
    );
    assert_eq!(kept, YES);

    // …and a thread that joins later finds the same global object (M19)
    let (mut later, _later_thread) = join(&engine);
    let tools = expression_text(&mut later, "typeof KetteTools").expect("a string");
    assert_eq!(tools, "undefined");
}
