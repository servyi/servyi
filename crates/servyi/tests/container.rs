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

use servyi::{poll_protocol, seen_of, send_protocol, TcpConnection};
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

/// reborrow a connection as the trait object the protocols take
fn repl(conn: &mut TcpConnection) -> &mut dyn servyi_servatui::RawConnection {
    conn
}
