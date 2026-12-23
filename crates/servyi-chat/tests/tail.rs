//! the scenario literals and the poll counts are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

//! The chat's tests: the background over a real server — `get_context`
//! periodically, all received messages enumerated, the unseen ones
//! printed, each once.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};

use servyi::{poll_protocol, seen_of, send_protocol, serve, Seen, TcpConnection};
use servyi_servatui::{BufferConsole, NoInput, TypedConnection as _};

/// The loopback, where the tests bind.
fn ip() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// One `get_context` answer's unseen messages, tracked against what
/// is printed.
fn unseen(printed: &mut HashSet<String>, seen: Vec<Seen>) -> Vec<(String, String)> {
    seen.into_iter()
        .filter(|one| printed.insert(one.id.clone()))
        .map(|one| (one.id, one.text))
        .collect()
}

#[test]
fn the_background_prints_each_message_once_as_it_appears() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let agent = dir.path().join("agent");
    let bound = serve(ip(), 0, &agent, None).expect("the server binds");

    // the message the chat sends, then a second from another client —
    // messages appearing after the tail began
    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the chat connects");
    let protocol = send_protocol();
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let _raw = protocol
        .run_client(
            "from the chat",
            repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let mut other = TcpConnection::connect(bound.ip, bound.port).expect("another client connects");
    other
        .send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "from elsewhere",
            repl(&mut other),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let theirs: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");

    // the tail: the first poll prints both, the second prints nothing
    // new, a third message appears and the next poll prints it alone —
    // one command per connection, as the framework serves it
    let mut printed = HashSet::new();
    let poll = poll_protocol();
    for _ in 0..2 {
        let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the tail connects");
        conn.send_typed(&poll.name).expect("the command is sent");
        let raw = poll
            .run_client("", repl(&mut conn), &mut BufferConsole::new(), &mut NoInput)
            .expect("the poll runs");
        let seen = seen_of(&raw).expect("the answer is read");
        let fresh = unseen(&mut printed, seen);
        if fresh.is_empty() {
            // the second poll: nothing new
        } else {
            // the first poll: both messages, in the context's order,
            // the second the id its send answered
            assert_eq!(fresh.len(), 2, "{fresh:?}");
            assert_eq!(fresh[0].1, "from the chat");
            assert_eq!(
                (fresh[1].0.clone(), fresh[1].1.clone()),
                (theirs.id.clone(), "from elsewhere".to_string())
            );
        }
    }

    // a third message appears after the tail has printed twice
    let mut other = TcpConnection::connect(bound.ip, bound.port).expect("another client connects");
    other
        .send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "the last",
            repl(&mut other),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs");
    let third: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");

    let mut conn = TcpConnection::connect(bound.ip, bound.port).expect("the tail connects");
    conn.send_typed(&poll.name).expect("the command is sent");
    let raw = poll
        .run_client("", repl(&mut conn), &mut BufferConsole::new(), &mut NoInput)
        .expect("the poll runs");
    let seen = seen_of(&raw).expect("the answer is read");
    let fresh = unseen(&mut printed, seen);
    // only the new message, each id printed once
    assert_eq!(fresh, vec![(third.id, "the last".to_string())]);
}

/// reborrow a connection as the trait object the protocols take
fn repl(conn: &mut TcpConnection) -> &mut dyn servyi_servatui::RawConnection {
    conn
}
