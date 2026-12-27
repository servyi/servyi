//! the scenario literals and the poll counts are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

//! The server's tests: the startup the binary owns (the repository,
//! the stash and reset), and the protocols served over a real TCP
//! connection.

use std::net::{IpAddr, Ipv4Addr};

use servyi::{poll_protocol, seen_of, send_protocol, serve, TcpConnection};
use servyi_runtime::context::ContextStore;
use servyi_servatui::{BufferConsole, NoInput, TypedConnection as _};

/// The loopback, where the tests bind.
fn ip() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// How many commits the repository at `agent` holds.
fn commits(agent: &std::path::Path) -> usize {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(agent)
        .args(["rev-list", "--count", "HEAD"])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git rev-list failed");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("a count")
}

#[test]
fn the_startup_makes_the_folder_and_the_repository() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    servyi::startup(&agent).expect("the startup runs");
    // the folder, the code, the repository, the first commit
    assert!(agent.is_dir());
    assert!(agent.join("code.ts").is_file());
    assert!(agent.join(".git").is_dir());
    assert_eq!(commits(&agent), 1);
    // a second startup over the same folder commits nothing new
    servyi::startup(&agent).expect("the startup runs again");
    assert_eq!(commits(&agent), 1);
}

#[test]
fn the_startup_stashes_and_resets_a_stray_change_to_the_code() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    servyi::startup(&agent).expect("the startup runs");
    let code = agent.join("code.ts");
    // a stray write to the code — a bare write, never trusted (2.7)
    std::fs::write(&code, "var STRAY = 1;\n").expect("the stray is written");
    servyi::startup(&agent).expect("the startup runs again");
    // the file is back to the committed version, the stray stashed
    let text = std::fs::read_to_string(&code).expect("the code is read");
    assert!(text.contains("TRANSITIONS"), "{text}");
    assert!(!text.contains("STRAY"), "{text}");
    // and the stash holds the stray, should a human want it back
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["stash", "list"])
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git stash list failed");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("stash@"),
        "the stray is stashed"
    );
}

#[test]
fn the_protocols_serve_the_root_over_tcp() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    let bound = serve(ip(), 0, &agent, None).expect("the server binds");
    assert_eq!(bound.agent, agent);

    // send: a message to the root subagent, the id the message took.
    // The ids are the root's children — numbered by the context id's
    // own counter, shared across the process — so the test pins the
    // consistency, not the numbers
    let protocol = send_protocol();
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "hello, root",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let first: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");

    // a second send takes the next id
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects again");
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "and again",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let second: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");
    assert_ne!(first.id, second.id);

    // poll: the root's messages, in the context's order — the ids the
    // sends answered, the texts sent
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    let protocol = poll_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the poll runs");
    let seen = seen_of(&raw).expect("the answer is read");
    let messages: Vec<(String, String)> = seen.into_iter().map(|one| (one.id, one.text)).collect();
    assert_eq!(
        messages,
        vec![
            (first.id, "hello, root".to_string()),
            (second.id, "and again".to_string()),
        ]
    );

    // and the store on disk agrees: the messages live in the agent's
    // memory, under the root's name
    let store = ContextStore::open(dir.path()).expect("the store opens");
    let context = store.current_context("0").expect("the root's context");
    assert!(context.contains("hello, root"), "{context}");
    assert!(context.contains("and again"), "{context}");
}

#[test]
fn the_poll_answers_what_the_context_renders() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    let bound = serve(ip(), 0, &agent, None).expect("the server binds");
    // the messages go through the protocol, for the server's store is
    // the one the poll answers from — a summary's rendering is the
    // runtime crate's own pin
    let protocol = send_protocol();
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let _raw = protocol
        .run_client(
            "the long text",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");

    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    let protocol = poll_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the poll runs");
    let seen = seen_of(&raw).expect("the answer is read");
    assert_eq!(
        seen.into_iter().map(|one| one.text).collect::<Vec<_>>(),
        vec!["the long text".to_string()]
    );
}

#[test]
fn the_server_serves_off_the_loopback() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    // the container shape (2.11): the default bind is every interface,
    // so the chat reaches it at the host's own address — the address
    // asked of the routing table, for a UDP connect routes without
    // sending
    let any = std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    let bound = serve(any, 0, &agent, None).expect("the server binds");
    let probe = std::net::UdpSocket::bind((any, 0)).expect("the probe binds");
    probe
        .connect((std::net::Ipv4Addr::new(8, 8, 8, 8), 80))
        .expect("the probe routes");
    let reachable = probe.local_addr().expect("the route's address").ip();
    assert!(
        !reachable.is_loopback(),
        "the route's address is the loopback — the host is offline"
    );
    let mut conn = TcpConnection::connect(reachable, bound.port).expect("the chat reaches it");
    let protocol = send_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let mut console = BufferConsole::new();
    let _raw = protocol
        .run_client("across", conn_repl(&mut conn), &mut console, &mut NoInput)
        .expect("the send runs");
    assert!(!console.lines.is_empty());
}

#[test]
fn the_llm_is_held_whole_and_validated_at_the_start() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    // a whole LLM, held from the start: the address is validated when
    // the server binds, so a malformed one is a failed start
    let held = servyi_runtime::llm::ChatConfig::new(
        "http://host.docker.internal:8787",
        "zai/glm-5.3-flash",
    );
    let bound = serve(ip(), 0, &agent, Some(held)).expect("the server binds");
    let _ = bound;

    // a malformed address: the start fails, the server never comes up
    let other = tempfile::tempdir().expect("another temporary directory");
    let broken = servyi_runtime::llm::ChatConfig::new("not a url", "any");
    assert!(serve(ip(), 0, &other.path().join("agent"), Some(broken)).is_err());
}

/// How long the reply may take to land: the worker asks behind the
/// send, the mock answers in milliseconds, and the bound covers the
/// scheduler's worst.
const THE_REPLY_LANDS: std::time::Duration = std::time::Duration::from_secs(5);
/// How much slower the mock's round trip is than the send's answer —
/// the answer must carry none of it.
const THE_MOCK_ROUND_TRIP: std::time::Duration = std::time::Duration::from_millis(300);
/// The messages two rounds leave in the context: two asks, two
/// replies.
const THE_MESSAGES_OF_TWO_ROUNDS: usize = 4;
/// The messages one round leaves: the ask and its reply.
const THE_MESSAGES_OF_ONE_ROUND: usize = 2;
/// How often the poll looks for the worker's reply.
const LOOK_FOR_REPLY: std::time::Duration = std::time::Duration::from_millis(20);

/// The root's messages once the two rounds' replies have landed —
/// polled until then, bounded; `None` past the bound. The ids are not
/// pinned: the root's child counter is a process-wide singleton, so
/// other tests' messages shift them.
fn wait_for_messages(
    bound: &servyi::Bound,
    within: std::time::Duration,
    at_least: usize,
) -> Option<Vec<(String, String)>> {
    let deadline = std::time::Instant::now() + within;
    loop {
        let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
        let protocol = poll_protocol();
        conn.send_typed(&protocol.name)
            .expect("the command is sent");
        let raw = protocol
            .run_client(
                "",
                conn_repl(&mut conn),
                &mut BufferConsole::new(),
                &mut NoInput,
            )
            .expect("the poll runs");
        let seen: Vec<(String, String)> = seen_of(&raw)
            .expect("the answer is read")
            .into_iter()
            .map(|one| (one.id, one.text))
            .collect();
        if seen.len() >= at_least {
            return Some(seen);
        }
        if std::time::Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(LOOK_FOR_REPLY);
    }
}

/// How long the endpoint waits for an ask that may not come: a fault
/// that suppresses the asks (the LLM never held) must not leave the
/// answerer wedged in accept for ever — it gives up, and the join
/// behind it returns. The loop test exercises this under the fault
/// that drops the LLM: its asks-assert runs only because the join
/// came back.
const NO_ASK: std::time::Duration = std::time::Duration::from_secs(5);
/// How often the endpoint looks for an ask while it waits.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(5);

/// The next ask on `listener`, or `None` when none came for
/// [`NO_ASK`] — the wait is bounded, so the answerer always returns.
fn next_ask(listener: &std::net::TcpListener) -> std::io::Result<Option<std::net::TcpStream>> {
    let give_up_at = std::time::Instant::now() + NO_ASK;
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                // a connection taken from a nonblocking listener is
                // nonblocking too
                socket.set_nonblocking(false)?;
                return Ok(Some(socket));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= give_up_at {
                    return Ok(None);
                }
                std::thread::sleep(LOOK_AGAIN);
            }
            Err(e) => return Err(e),
        }
    }
}

/// The mock LLM endpoint, in a thread of this test: it answers the
/// replies in order — the same SSE wire a real endpoint streams — and
/// joins into every request it was asked, whole bytes, in arrival
/// order. The record of what the server asked. Its wait for each ask
/// is bounded: where none comes, it returns with what it has.
fn llm_endpoint(replies: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind((ip(), 0)).expect("a local port");
    let port = listener.local_addr().expect("the address").port();
    let answerer = std::thread::spawn(move || {
        listener
            .set_nonblocking(true)
            .expect("a listener that can look without waiting");
        let mut asked = Vec::new();
        for reply in replies {
            let Some(mut socket) = next_ask(&listener).expect("the ask arrives") else {
                break;
            };
            // everything one request says, read until a quiet gap
            use std::io::Read as _;
            socket
                .set_read_timeout(Some(std::time::Duration::from_millis(300)))
                .expect("a read timeout");
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                match socket.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => bytes.extend_from_slice(&buffer[..n]),
                    Err(_) => break, // the request leaves a gap
                }
            }
            asked.push(String::from_utf8_lossy(&bytes).into_owned());
            use std::io::Write as _;
            use std::net::Shutdown;
            let content = serde_json::to_string(&reply).expect("the reply is JSON");
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {{\"choices\":[{{\"delta\":{{\"content\":{content}}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
            );
            let _ = socket.write_all(answer.as_bytes());
            let _ = socket.shutdown(Shutdown::Both);
        }
        asked
    });
    (port, answerer)
}

/// The JSON body of one recorded request, from its first brace.
fn asked_body(request: &str) -> serde_json::Value {
    let start = request
        .bytes()
        .position(|b| b == b'{')
        .expect("a JSON body");
    serde_json::from_str(&request[start..]).expect("the body is JSON")
}

#[test]
fn the_llm_loop_answers_the_whole_context_over_rounds() {
    // the ruling this pins (2026-12-23): the ask is JUST the whole
    // context, no system message — one user message whose content is
    // every message's text, in the context's order
    let (port, answerer) = llm_endpoint(vec![
        "the reply one".to_string(),
        "the reply two".to_string(),
    ]);
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    let base = format!("http://127.0.0.1:{port}/v1");
    let held = servyi_runtime::llm::ChatConfig::new(&base, "the-model");
    let bound = serve(ip(), 0, &agent, Some(held)).expect("the server binds");

    // round one: the send answers with the message's id AT ONCE
    // (issue #43: the LLM's latency never holds the send), and the
    // reply lands in the same context behind it — the poll waits for
    // it, bounded
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    let protocol = send_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let began = std::time::Instant::now();
    let raw = protocol
        .run_client(
            "round one",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let answered_at_once = began.elapsed();
    let sent: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");
    let first_id = sent.id.clone();
    // the answer carried nothing of the LLM's latency: the mock's
    // round trip is slower than the whole send
    assert!(
        answered_at_once < THE_MOCK_ROUND_TRIP,
        "{answered_at_once:?}"
    );

    let seen = wait_for_messages(&bound, THE_REPLY_LANDS, THE_MESSAGES_OF_ONE_ROUND)
        .expect("the reply lands in the bound");
    // the ids are not pinned here: the root's child counter is a
    // process-wide singleton, so other tests' messages shift them —
    // what is pinned is the ORDER, the texts, and that the reply took
    // the next id of its own
    assert_eq!(
        seen.iter()
            .map(|(_id, text)| text.as_str())
            .collect::<Vec<_>>(),
        vec!["round one", "the reply one"]
    );
    assert_eq!(seen.len(), 2);
    // the sent message keeps its id in the poll's order, and the
    // reply took the next id of its own
    assert_eq!(seen[0].0, first_id);
    assert_ne!(seen[1].0, first_id);
    let reply_one = seen[1].0.clone();

    // round two: the context the LLM is asked with carries the first
    // exchange — the whole context, over rounds
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    let protocol = send_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "round two",
            conn_repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let second: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");
    assert_ne!(first_id, second.id);

    let seen: Vec<(String, String)> =
        wait_for_messages(&bound, THE_REPLY_LANDS, THE_MESSAGES_OF_TWO_ROUNDS)
            .expect("the reply lands in the bound");
    assert_eq!(
        seen.iter()
            .map(|(_id, text)| text.as_str())
            .collect::<Vec<_>>(),
        vec!["round one", "the reply one", "round two", "the reply two"]
    );
    assert_eq!(seen[0].0, first_id);
    assert_eq!(seen[1].0, reply_one);
    assert_ne!(seen[2].0, seen[3].0);

    // what the LLM received: two asks, each ONE user message — no
    // system message — the first the context at round one, the second
    // the context at round two: the whole context, its own earlier
    // reply included
    let asked = answerer.join().expect("the answerer is done");
    assert_eq!(asked.len(), 2, "the asks, in order");
    let first = asked_body(&asked[0]);
    assert_eq!(
        first["messages"],
        serde_json::json!([{ "role": "user", "content": "round one" }]),
        "{first}"
    );
    assert_eq!(first["model"], "the-model", "{first}");
    let second = asked_body(&asked[1]);
    assert_eq!(
        second["messages"],
        serde_json::json!([{
            "role": "user",
            "content": "round one\nthe reply one\nround two"
        }]),
        "{second}"
    );
}

/// reborrow a connection as the trait object the protocols take
fn conn_repl(conn: &mut TcpConnection) -> &mut dyn servyi_servatui::RawConnection {
    conn
}
