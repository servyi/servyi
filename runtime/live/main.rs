//! Against the real provider. Skipped unless asked for, and it needs two
//! variables, and a third where the key can be read:
//!
//! ```text
//! SERVYI_LLM_BASE      the OpenAI-compatible base URL
//! SERVYI_LLM_MODEL     the model
//! SERVYI_LLM_KEY_FILE  the file URL of the file that holds the API key — never the key.
//!                      Left out when the base URL is an LLM service's: it holds the key
//! ```
//!
//! Inside a container the base URL is the service's, and there is no key here at all:
//!
//! ```text
//! SERVYI_LLM_BASE=http://host.docker.internal:8787 SERVYI_LLM_MODEL=glm-5.3-flash \
//!   cargo +nightly-2026-09-21 test -p servyi-runtime -- --ignored --test live --nocapture
//! ```
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::Engine;
use servyi_runtime::llm::{Chat, ChatConfig, Llm};
use servyi_runtime::task::Runner;

const KEY_FILE: &str = "SERVYI_LLM_KEY_FILE";
const BASE: &str = "SERVYI_LLM_BASE";
const MODEL: &str = "SERVYI_LLM_MODEL";
const SUMS: [(u32, u32); 2] = [(2, 3), (17, 25)];

/// The provider the environment names, or `None` when it names none.
fn provider() -> Option<Chat> {
    let base = std::env::var(BASE).ok()?;
    let model = std::env::var(MODEL).ok()?;
    // a key file when one is named; none when the endpoint is an LLM service
    let config = match std::env::var(KEY_FILE) {
        Ok(key_file) => ChatConfig::new(&base, &model).with_key_file(&key_file),
        Err(_) => ChatConfig::new(&base, &model),
    };
    Some(Chat::new(config).expect("the client is built"))
}

#[test]
#[ignore = "asks the real provider; see the module documentation"]
fn the_provider_answers() {
    let Some(chat) = provider() else {
        eprintln!("skipped: {KEY_FILE}, {BASE} and {MODEL} name the provider");
        return;
    };
    let started = std::time::Instant::now();
    let reply = chat
        .ask("Reply with exactly the word pong and nothing else.")
        .expect("a reply");
    eprintln!("reply in {:?}: {reply}", started.elapsed());
    assert!(reply.to_lowercase().contains("pong"), "{reply}");
}

#[test]
#[ignore = "asks the real provider; see the module documentation"]
fn the_provider_adds_numbers() {
    let Some(chat) = provider() else {
        eprintln!("skipped: {KEY_FILE}, {BASE} and {MODEL} name the provider");
        return;
    };
    let llm: Arc<dyn Llm> = Arc::new(chat);
    for (a, b) in SUMS {
        let reply = llm
            .ask(&format!("What is {a} + {b}? Reply with just the number."))
            .expect("a reply");
        eprintln!("{a} + {b} -> {reply}");
        assert!(reply.contains(&(a + b).to_string()), "{reply}");
    }
}

const RUNTIME_DIR: &str = "agent";
const CODE: &str = "code.ts";
const RECOVERIES: usize = 3;
const PRIMES: &str = "
var TRANSITIONS = {
  ask: function (s) {
    return ['Name the ' + s.how_many + ' smallest prime numbers. Reply with a JSON array of the numbers and nothing else.', { next_transition: 'use', how_many: s.how_many }];
  },
  use: function (s) { return { primes: get_current_context(CTX_ID) }; }
};
";
const ONLY_USE: &str = "
var TRANSITIONS = {
  use: function (s) { return { ok: true, n: s.n }; }
};
";

/// The provider's client, keeping what it was asked, how long each ask took,
/// and what came back — the texts, never the key.
struct Timed {
    client: Chat,
    asks: Arc<Mutex<Vec<(Duration, String)>>>,
    replies: Arc<Mutex<Vec<String>>>,
}

impl Llm for Timed {
    fn ask(&self, text: &str) -> Result<String, String> {
        let started = Instant::now();
        let reply = self.client.ask(text);
        let took = started.elapsed();
        self.asks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((took, text.to_string()));
        if let Ok(reply) = &reply {
            self.replies
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(reply.clone());
        }
        reply
    }
}

/// A runner over a fresh directory that holds `code`, asking `llm`.
fn runner(llm: Arc<dyn Llm>, code: &str, dir: &std::path::Path) -> Runner {
    let agent = dir.join(RUNTIME_DIR);
    std::fs::create_dir_all(&agent).expect("the runtime directory");
    std::fs::write(agent.join(CODE), code).expect("the code is written");
    let store = Arc::new(ContextStore::open(dir).expect("the store opens"));
    let engine = Engine::new(store).expect("the engine starts");
    Runner::new(engine, llm).expect("a runner")
}

#[test]
#[ignore = "asks the real provider; see the module documentation"]
fn a_thread_runs_on_the_real_provider() {
    let Some(chat) = provider() else {
        eprintln!("skipped: {KEY_FILE}, {BASE} and {MODEL} name the provider");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let thread = ContextId::root().new_child();
    let id = thread.to_string();

    let result = runner(Arc::new(chat), PRIMES, dir.path())
        .run(&thread, r#"{"next_transition":"ask","how_many":"three"}"#)
        .expect("the thread finishes");

    let result: serde_json::Value = serde_json::from_str(&result).expect("the Result is JSON");
    eprintln!("the Result: {result}");
    // the reply to the transition's prompt is all the thread has in its context
    let primes = result["primes"].as_str().expect("the context, as text");
    assert!(primes.contains(&format!("--- {id}.1 ---")), "{primes}");
    assert!(primes.contains('2') && primes.contains('5'), "{primes}");
}

#[test]
#[ignore = "asks the real provider; see the module documentation"]
fn the_real_provider_repairs_a_state() {
    let Some(chat) = provider() else {
        eprintln!("skipped: {KEY_FILE}, {BASE} and {MODEL} name the provider");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let thread = ContextId::root().new_child();
    let id = thread.to_string();
    let asks = Arc::new(Mutex::new(Vec::new()));
    let replies = Arc::new(Mutex::new(Vec::new()));
    let llm: Arc<dyn Llm> = Arc::new(Timed {
        client: chat,
        asks: Arc::clone(&asks),
        replies: Arc::clone(&replies),
    });

    // the state names a transition the code does not have
    let run = runner(llm, ONLY_USE, dir.path())
        .recoveries(RECOVERIES)
        .run(&thread, r#"{"next_transition":"nope","n":4}"#);

    // what was asked, and what came back, before anything is asserted
    let asks = asks.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let replies = replies.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for ((took, asked), reply) in asks.iter().zip(replies.iter()) {
        eprintln!("[{took:?}] {asked}\n--- and the reply:\n{reply}\n");
    }
    let store = ContextStore::open(dir.path()).expect("the store opens again");
    let context = store.current_context(&id).expect("the view is there");
    eprintln!("the context after the recovery:\n{context}");

    // A fault is not a crash (I7): the thread went to recovery and went on to
    // a Result. How the model repairs — the state, or the code — is its
    // choice (2.9), and this test does not presume it: it has seen the model
    // define the missing transition; it may as well send the state on to an
    // existing one. The thread's data survives either way.
    let result = run.expect("the thread finishes after its recovery");
    assert_eq!(asks.len(), ONE_RECOVERY);
    let result: serde_json::Value = serde_json::from_str(&result).expect("the Result is JSON");
    eprintln!("the Result: {result}");
    assert_eq!(result["n"], KEEP_N);
}

const ONE_RECOVERY: usize = 1;
const KEEP_N: u64 = 4;
