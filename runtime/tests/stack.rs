//! The whole chain in one test (`docs/design.md`, 2.1–2.9): a thread's
//! loop, through the real client, through the real LLM service, in front
//! of a provider that answers from a script.
//!
//! The loop tests fake the LLM at the trait (`tests/loop.rs`); the client
//! tests fake the transitions (`tests/llm.rs`). Nothing is faked here
//! between the loop and the wire: the lookup by name, the round trip, the
//! store, the ask, the reply into the context, a recovery's JavaScript —
//! all through `Chat` over the LLM service, with the service's key the
//! only authorization on the wire.
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use servyi_llm_service::mock::{Provider, Reply};
use servyi_llm_service::{serve, Config, ProviderConfig, Service};
use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::Engine;
use servyi_runtime::llm::{Chat, ChatConfig};
use servyi_runtime::task::Runner;

/// The one key the service is started with: the provider sees it, the
/// client never has it.
const SERVICE_KEY: &str = "the-service-s-key";
const SERVICE_PROVIDER: &str = "test";
/// Where the scripted provider's endpoint sits, under its address.
const PROVIDER_PATH: &str = "/v1";
const MODEL: &str = "the-model";
const RUNTIME_DIR: &str = "agent";
const CODE: &str = "code.ts";
const ANSWERED: u16 = 200;

/// What the context makes of a message: its block.
fn block(id: &str, text: &str) -> String {
    format!("--- {id} ---\n{text}\n")
}

/// One chunk of the provider's stream, carrying `content`.
fn chunk(content: &str) -> String {
    format!(
        "data: {}\n\n",
        serde_json::json!({"choices": [{"delta": {"content": content}}]})
    )
}

/// The last chunk of a whole stream, then the end marker.
const STREAM_END: &str =
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// A whole reply, streamed in the `parts` a provider sends it in.
fn stream(parts: &[&str]) -> String {
    parts.iter().map(|part| chunk(part)).collect::<String>() + STREAM_END
}

/// The LLM service in front of the scripted provider that answers
/// `replies`, and the provider: the service's address is what the client
/// is given, and the provider keeps what it was asked.
fn chain(replies: Vec<Reply>) -> (String, Provider) {
    let provider = Provider::new(PROVIDER_PATH, replies);
    let front = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let address = format!("http://{}", front.local_addr().expect("an address"));
    let held = Arc::new(
        Service::new(Config::One(ProviderConfig {
            provider: SERVICE_PROVIDER.to_string(),
            url: provider.base().to_string(),
            keys: vec![SERVICE_KEY.to_string()],
        }))
        .expect("the service is built"),
    );
    let _serving = thread::spawn(move || serve(front, held));
    (address, provider)
}

/// A runner whose threads ask the LLM service at `address`, over `dir`,
/// running the code at `agent/code.ts`.
fn runner(address: &str, dir: &Path, code: &str) -> Runner {
    let agent = dir.join(RUNTIME_DIR);
    std::fs::create_dir_all(&agent).expect("the runtime directory");
    std::fs::write(agent.join(CODE), code).expect("the code is written");
    let chat = Chat::new(ChatConfig::new(address, MODEL)).expect("the service's address is a URL");
    let store = Arc::new(ContextStore::open(dir).expect("the store opens"));
    let engine = Engine::new(store).expect("the engine starts");
    Runner::new(engine, Arc::new(chat)).expect("a runner")
}

fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text)
        .map_err(|e| format!("not JSON: {text:?}: {e}"))
        .expect("JSON")
}

/// The JSON body of one request the provider was asked.
fn body_of(asked: &servyi_llm_service::mock::Asked) -> serde_json::Value {
    serde_json::from_str(&asked.body).expect("the body is JSON")
}

const COUNTING: &str = "
var TRANSITIONS = {
  ask: function (s) {
    return ['prompt ' + s.n, { next_transition: s.n < LIMIT ? 'ask' : 'use', n: s.n + 1 }];
  },
  use: function (s) { return { n: s.n, context: get_current_context(CTX_ID) }; }
};
var LIMIT = 2;
";
const START_AT_ONE: &str = r#"{"next_transition":"ask","n":1}"#;

#[test]
fn a_thread_runs_the_whole_chain_and_its_replies_join_its_context() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (address, provider) = chain(vec![
        Reply::AtOnce(ANSWERED, stream(&["fir", "st"])),
        Reply::AtOnce(ANSWERED, stream(&["second"])),
    ]);
    let thread = ContextId::root().new_child();
    let id = thread.to_string();

    let result = runner(&address, dir.path(), COUNTING)
        .run(&thread, START_AT_ONE)
        .expect("the thread finishes");

    // the Result, with the replies as the thread's context
    assert_eq!(
        json_of(&result),
        serde_json::json!({
            "n": 3,
            "context": format!(
                "{}{}",
                block(&format!("{id}.1"), "first"),
                block(&format!("{id}.2"), "second")
            ),
        })
    );

    // what went over the wire: two asks, through the service, under its key
    let asked = provider.asked();
    assert_eq!(asked.len(), 2, "{:?}", asked);
    for a in &asked {
        assert_eq!(a.path, "/v1/chat/completions", "{:?}", a.body);
        assert_eq!(
            a.authorization.as_deref(),
            Some(format!("Bearer {SERVICE_KEY}").as_str()),
            "the service's key, and only it"
        );
    }
    // the first ask goes out over an empty context, the second over the
    // first reply's block
    assert_eq!(body_of(&asked[0])["messages"][0]["content"], "prompt 1");
    assert_eq!(
        body_of(&asked[1])["messages"][0]["content"],
        format!("{}\n\nprompt 2", block(&format!("{id}.1"), "first"))
    );
}

const ONLY_USE: &str = "
var TRANSITIONS = {
  use: function (s) { return { ok: true, n: s.n }; }
};
";
const NAMELESS: &str = r#"{"next_transition":"nope","n":4}"#;

#[test]
fn a_recovery_runs_the_whole_chain() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    // the reply carries the repair with real line breaks: the fence the
    // recovery looks for is a line of its own
    const REPAIR: &str = "Sure.\n```js\nstate.next_transition = 'use';\n```\nThat fixes it.";
    let (address, provider) = chain(vec![Reply::AtOnce(ANSWERED, stream(&[REPAIR]))]);
    let thread = ContextId::root().new_child();
    let id = thread.to_string();

    let result = runner(&address, dir.path(), ONLY_USE)
        .run(&thread, NAMELESS)
        .expect("the thread finishes after its recovery");

    assert_eq!(json_of(&result), serde_json::json!({"ok": true, "n": 4}));

    // the fault went into the context the service passed on, and the
    // repair the model sent ran in the environment of the state
    let asked = provider.asked();
    assert_eq!(asked.len(), 1, "{:?}", asked);
    let content = body_of(&asked[0])["messages"][0]["content"]
        .as_str()
        .expect("text")
        .to_string();
    assert!(
        content.contains(&format!(
            "--- {id}.1 ---\nFAULT: The state names the transition \"nope\", and TRANSITIONS has no such function."
        )),
        "{content}"
    );
}
