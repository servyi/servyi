//! The container's scenario literals, commands and counts are test
//! data; they are the one class the inline_literal policy exempts via
//! allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

//! The end-to-end through a real container: the server's binary inside
//! (debian with git, the working directory mounted), the client outside
//! through the published port. Runs where a container runtime exists —
//! CI's runner has docker; the development sandbox may not, and the
//! test says so and stands down rather than pass vacuously pretending.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use servyi::{poll_protocol, seen_of, send_protocol, TcpConnection, DEFAULT_PORT};
use servyi_servatui::{BufferConsole, NoInput, TypedConnection as _};

/// The address the client connects at, outside the container.
fn ip() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// How long the container may take to come up: the image, the package
/// install, the server's start.
const CONTAINER_START: Duration = Duration::from_secs(240);

/// The image the container runs: debian, with git installed for the
/// startup's repository.
const IMAGE: &str = "debian:bookworm-slim";

/// Whether a container runtime answers.
fn docker_works() -> bool {
    Command::new("docker")
        .arg("info")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// A free port on the host, for the container to publish.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("0.0.0.0:0").expect("the probe binds");
    listener.local_addr().expect("the probe's address").port()
}

/// Wait until the server answers a full protocol round-trip — a bare
/// TCP connect is a docker port-proxy false positive (the proxy
/// accepts before the container's server listens, then resets).
fn wait_for(ip: IpAddr, port: u16) -> bool {
    let began = Instant::now();
    while began.elapsed() < CONTAINER_START {
        if let Ok(mut conn) = TcpConnection::connect(ip, port) {
            let poll = poll_protocol();
            if conn.send_typed(&poll.name).is_ok()
                && poll
                    .run_client("", repl(&mut conn), &mut BufferConsole::new(), &mut NoInput)
                    .is_ok()
            {
                return true;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    false
}

#[test]
fn the_server_serves_inside_a_real_container() {
    if !docker_works() {
        // no runtime here: this test stands down — it runs where one
        // exists (CI), and says so instead of passing vacuously
        eprintln!("no docker: the container end-to-end stands down");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_servyi"));
    let _bytes = std::fs::copy(&binary, dir.path().join("servyi")).expect("the binary is copied");
    let port = free_port();
    let run = Command::new("docker")
        .args(["run", "--rm", "-d"])
        .arg("-v")
        .arg(format!("{}:/work", dir.path().display()))
        .arg("-w")
        .arg("/work")
        .arg("-p")
        .arg(format!("{port}:{}", servyi::DEFAULT_PORT))
        .arg(IMAGE)
        .args(["sh", "-c"])
        .arg("apt-get update -qq >/dev/null && apt-get install -y -qq git >/dev/null && exec ./servyi")
        .output()
        .expect("docker runs the container");
    assert!(
        run.status.success(),
        "docker refused the container: {}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let container = String::from_utf8_lossy(&run.stdout).trim().to_string();

    // the server inside answers the client outside
    assert!(wait_for(ip(), port), "the container's server never came up");
    let protocol = send_protocol();
    let mut conn = TcpConnection::connect(ip(), port).expect("the client connects");
    conn.send_typed(&protocol.name)
        .expect("the command is sent");
    let raw = protocol
        .run_client(
            "from outside",
            repl(&mut conn),
            &mut BufferConsole::new(),
            &mut NoInput,
        )
        .expect("the send runs through the boundary");
    let sent: servyi::Sent = serde_json::from_slice(&raw).expect("the answer is read");

    let mut conn = TcpConnection::connect(ip(), port).expect("the client connects again");
    let poll = poll_protocol();
    conn.send_typed(&poll.name).expect("the command is sent");
    let raw = poll
        .run_client("", repl(&mut conn), &mut BufferConsole::new(), &mut NoInput)
        .expect("the poll runs");
    let seen = seen_of(&raw).expect("the answer is read");
    assert_eq!(
        seen.into_iter()
            .map(|one| (one.id, one.text))
            .collect::<Vec<_>>(),
        vec![(sent.id, "from outside".to_string())]
    );

    // the startup ran INSIDE: the agent folder the mount holds has the
    // repository and the committed code (#27), read from outside
    let agent = dir.path().join("agent");
    assert!(agent.join(".git").is_dir(), "the repository is there");
    let log = Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["log", "-1", "--format=%s"])
        .output()
        .expect("git reads the mount's repository");
    assert!(log.status.success(), "git read the mount's repository");
    assert_eq!(
        String::from_utf8_lossy(&log.stdout).trim(),
        "the first code"
    );

    let _stop = Command::new("docker")
        .args(["rm", "-f", &container])
        .output()
        .expect("docker stops the container");
}

/// A workspace binary's path: the same build this test was built by,
/// in the target directory that build used. A cross-crate binary has
/// no `CARGO_BIN_EXE_` — only this crate's own does.
fn workspace_binary(name: &str) -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .ancestors()
        .nth(2)
        .expect("the workspace root: crates/servyi sits two up from it");
    let target = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("target"));
    let binary = target.join("debug").join(name);
    assert!(
        binary.exists(),
        "the binary is not built: {}",
        binary.display()
    );
    binary
}

#[test]
fn the_whole_stack_runs_inside_one_container() {
    if !docker_works() {
        // no runtime here: this test stands down — it runs where one
        // exists (CI), and says so instead of passing vacuously
        eprintln!("no docker: the in-container stack stands down");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let _bytes = std::fs::copy(env!("CARGO_BIN_EXE_servyi"), dir.path().join("servyi"))
        .expect("the server binary is copied");
    let _bytes = std::fs::copy(
        workspace_binary("servyi-chat"),
        dir.path().join("servyi-chat"),
    )
    .expect("the chat binary is copied");
    let port = free_port();
    let run = Command::new("docker")
        .args(["run", "--rm", "-d"])
        .arg("-v")
        .arg(format!("{}:/work", dir.path().display()))
        .arg("-w")
        .arg("/work")
        .arg("-p")
        .arg(format!("{port}:{DEFAULT_PORT}"))
        .arg(IMAGE)
        .args(["sh", "-c"])
        .arg("apt-get update -qq >/dev/null && apt-get install -y -qq git >/dev/null && exec ./servyi >/work/server.log 2>&1")
        .output()
        .expect("docker runs the container");
    assert!(
        run.status.success(),
        "docker refused the container: {}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let container = String::from_utf8_lossy(&run.stdout).trim().to_string();

    // the observation window: the server answers a full round-trip
    assert!(wait_for(ip(), port), "the container's server never came up");

    // the whole stack inside: the chat runs in the same container —
    // docker exec enters the container's own namespaces, so its
    // loopback is the container's, and the defaults pairing is what
    // carries it: the server bound every interface, the chat connected
    // at the loopback. bounded by a timeout: the tail runs forever by
    // design, and the timeout's kill is the expected exit, not a
    // failure — the output is what is asserted
    let spoke = Command::new("docker")
        .args(["exec", &container])
        .args(["timeout", "12", "/work/servyi-chat"])
        .args(["send", "from the chat inside"])
        .output()
        .expect("docker runs the chat inside");
    let spoke = String::from_utf8_lossy(&spoke.stdout).to_string();

    // the message, taken from the server's own answer to this test's
    // poll — the id from the answer, not parsed out of anyone's output
    let mut conn = TcpConnection::connect(ip(), port).expect("the client connects");
    let poll = poll_protocol();
    conn.send_typed(&poll.name).expect("the command is sent");
    let raw = poll
        .run_client("", repl(&mut conn), &mut BufferConsole::new(), &mut NoInput)
        .expect("the poll runs");
    let seen = seen_of(&raw).expect("the answer is read");
    assert_eq!(
        seen.into_iter()
            .map(|one| (one.id, one.text))
            .collect::<Vec<_>>(),
        vec![("1".to_string(), "from the chat inside".to_string())]
    );
    // the id is the context's own numbering: the first message in a
    // fresh context is 1 — pinned here from the server's answer, and
    // the chat's output must agree with it (the cross-check: two
    // clients, one answer)
    let id = "1";

    // the chat's own send line, and the tail printing the message back
    // under the same id the server answered
    assert!(spoke.contains("sent as "), "{spoke}");
    assert!(spoke.contains(&format!("--- {id} ---")), "{spoke}");
    assert!(spoke.contains("from the chat inside"), "{spoke}");

    // the server's log, read from the mount: the default bind in its
    // own words, and the agent folder in the working directory
    let log = std::fs::read_to_string(dir.path().join("server.log")).expect("the server's log");
    assert!(
        log.contains(&format!("serving on 0.0.0.0:{DEFAULT_PORT}")),
        "{log}"
    );
    let agent = dir.path().join("agent");
    assert!(agent.join(".git").is_dir(), "the repository is there");
    let committed = Command::new("git")
        .arg("-C")
        .arg(&agent)
        .args(["log", "-1", "--format=%s"])
        .output()
        .expect("git reads the mount's repository");
    assert!(
        committed.status.success(),
        "git read the mount's repository"
    );
    assert_eq!(
        String::from_utf8_lossy(&committed.stdout).trim(),
        "the first code"
    );

    let _stop = Command::new("docker")
        .args(["rm", "-f", &container])
        .output()
        .expect("docker stops the container");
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
fn the_llm_loop_runs_inside_one_container() {
    if !docker_works() {
        // no runtime here: this test stands down — it runs where one
        // exists (CI), and says so instead of passing vacuously
        eprintln!("no docker: the in-container LLM loop stands down");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    for name in ["servyi", "servyi-chat", "mock-llm"] {
        let _bytes = std::fs::copy(workspace_binary(name), dir.path().join(name))
            .expect("the binary is copied");
    }
    // the whole loop inside one container: the mock LLM (the wire's
    // stand-in, recording what it is asked), the server holding it,
    // the chat talking to the server — each in the container, talking
    // to the next at the container's own loopback
    let port = free_port();
    let run = Command::new("docker")
        .args(["run", "--rm", "-d"])
        .arg("-v")
        .arg(format!("{}:/work", dir.path().display()))
        .arg("-w")
        .arg("/work")
        .arg("-p")
        .arg(format!("{port}:{DEFAULT_PORT}"))
        .arg(IMAGE)
        .args(["sh", "-c"])
        .arg(
            "apt-get update -qq >/dev/null \
             && apt-get install -y -qq git >/dev/null \
             && (./mock-llm --port 8787 \
                 --reply 'the reply one' --reply 'the reply two' \
                 --record /work/llm.log &) \
             && exec ./servyi --llm http://127.0.0.1:8787/v1 \
                 --model the-model >/work/server.log 2>&1",
        )
        .output()
        .expect("docker runs the container");
    assert!(
        run.status.success(),
        "docker refused the container: {}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let container = String::from_utf8_lossy(&run.stdout).trim().to_string();

    // the observation window: the server answers a full round-trip
    assert!(wait_for(ip(), port), "the container's server never came up");

    // round one, from inside: the send waits for the loop (the ask is
    // in the send's own handler), the tail prints the exchange — its
    // timeout is the expected exit, the output is what is asserted
    let round_one = Command::new("docker")
        .args(["exec", &container])
        .args(["timeout", "8", "/work/servyi-chat"])
        .args(["send", "round one"])
        .output()
        .expect("docker runs the chat's first round");
    let round_one = String::from_utf8_lossy(&round_one.stdout).to_string();
    assert!(round_one.contains("sent as 1"), "{round_one}");
    assert!(
        round_one.contains("--- 1 ---") && round_one.contains("round one"),
        "{round_one}"
    );
    assert!(
        round_one.contains("--- 2 ---") && round_one.contains("the reply one"),
        "{round_one}"
    );

    // round two: the context the LLM is asked with now carries the
    // first exchange
    let round_two = Command::new("docker")
        .args(["exec", &container])
        .args(["timeout", "8", "/work/servyi-chat"])
        .args(["send", "round two"])
        .output()
        .expect("docker runs the chat's second round");
    let round_two = String::from_utf8_lossy(&round_two.stdout).to_string();
    assert!(round_two.contains("sent as 3"), "{round_two}");

    // what servyi-chat received from servyi: the whole context, once,
    // in the context's order — the record of the exchange
    let context = Command::new("docker")
        .args(["exec", &container])
        .args(["timeout", "10", "/work/servyi-chat", "get-context"])
        .output()
        .expect("docker runs the chat's get-context");
    assert!(
        context.status.success(),
        "get-context exited whole: {}{}",
        String::from_utf8_lossy(&context.stdout),
        String::from_utf8_lossy(&context.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&context.stdout),
        "--- 1 ---\nround one\n--- 2 ---\nthe reply one\n--- 3 ---\nround two\n--- 4 ---\nthe reply two\n"
    );

    // what the LLM received from servyi: two asks, each ONE user
    // message — no system message — the first the context at round
    // one, the second the whole context at round two, its own earlier
    // reply included
    let recorded = std::fs::read_to_string(dir.path().join("llm.log"))
        .expect("the LLM's record is in the mount");
    let asked: Vec<&str> = recorded.lines().collect();
    assert_eq!(asked.len(), 2, "the asks, in order: {recorded}");
    let first = asked_body(asked[0]);
    assert_eq!(
        first["messages"],
        serde_json::json!([{ "role": "user", "content": "round one" }]),
        "{first}"
    );
    assert_eq!(first["model"], "the-model", "{first}");
    let second = asked_body(asked[1]);
    assert_eq!(
        second["messages"],
        serde_json::json!([{
            "role": "user",
            "content": "round one\nthe reply one\nround two"
        }]),
        "{second}"
    );

    // the server's log, read from the mount: the default bind, an LLM
    // held from the start
    let log = std::fs::read_to_string(dir.path().join("server.log")).expect("the server's log");
    assert!(
        log.contains(&format!("serving on 0.0.0.0:{DEFAULT_PORT}")),
        "{log}"
    );

    let _stop = Command::new("docker")
        .args(["rm", "-f", &container])
        .output()
        .expect("docker stops the container");
}

/// reborrow a connection as the trait object the protocols take
fn repl(conn: &mut TcpConnection) -> &mut dyn servyi_servatui::RawConnection {
    conn
}
