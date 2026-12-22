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
    let bound = serve(ip(), 0, &agent).expect("the server binds");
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
    let bound = serve(ip(), 0, &agent).expect("the server binds");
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

/// reborrow a connection as the trait object the protocols take
fn conn_repl(conn: &mut TcpConnection) -> &mut dyn servyi_servatui::RawConnection {
    conn
}
