//! The `servyi-chat` client: connects to the `servyi` server and
//! has `send` — a message to the root subagent (ctxid 0), then
//! the tail of its context: every message printed as it appears, the
//! printed ones tracked so each prints once (design 2.11) — and
//! `get-context` — the whole context printed once, and exit, its
//! name clap's own spelling (ruled 2026-12-23).

use std::collections::HashSet;
use std::net::IpAddr;

use clap::Parser;
use servyi::Seen;
use servyi::{poll_protocol, seen_of, send_protocol, TcpConnection, CHAT_IP, DEFAULT_PORT};
use servyi_servatui::{BufferConsole, NoInput, TypedConnection as _};

/// The poll command's argument: none.
const POLL_ARGS: &str = "";
/// The exit code of a failed run.
const EXIT_FAILURE: i32 = 1;

/// How often the tail polls the context: one second.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// The chat: `--ip` to find the server, `send` to talk to the root.
#[derive(Parser)]
#[command(name = "servyi-chat", about = "Talk to a servyi agent")]
struct Arguments {
    /// The address the server listens on; the default is the loopback,
    /// where the server the chat talks to runs beside it.
    #[arg(long, default_value = CHAT_IP)]
    ip: IpAddr,
    /// The port the server listens on.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// The subcommand to run.
    #[command(subcommand)]
    command: Command,
}

/// The one command for now.
#[derive(clap::Subcommand)]
enum Command {
    /// Send a message to the root subagent, then tail its context.
    Send {
        /// The message to send.
        message: String,
    },
    /// Print the root subagent's whole context, once, and exit.
    GetContext,
}

fn main() {
    let arguments = Arguments::parse();
    let failed = match arguments.command {
        Command::Send { message } => send_then_tail(arguments.ip, arguments.port, &message).err(),
        Command::GetContext => get_context(arguments.ip, arguments.port).err(),
    };
    if let Some(failed) = failed {
        eprintln!("{failed}");
        std::process::exit(EXIT_FAILURE);
    }
}

/// The whole context, printed once: one connection, one poll, every
/// message in the context's order — the record of what the chat
/// received from the server.
fn get_context(ip: IpAddr, port: u16) -> Result<(), String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    for Seen { id, text } in run_poll(&mut conn)? {
        print_message(&id, &text);
    }
    Ok(())
}

/// One `send` and then the tail: the message to the root subagent, and
/// every message of its context printed as it appears — each tracked,
/// so each prints once. Returns when the connection the tail rides
/// fails; between the polls the tail sleeps.
fn send_then_tail(ip: IpAddr, port: u16, message: &str) -> Result<(), String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    run_send(&mut conn, message)?;
    let mut printed = HashSet::new();
    loop {
        // one command per connection, as the framework serves it
        let mut conn = TcpConnection::connect(ip, port)?;
        for Seen { id, text } in run_poll(&mut conn)? {
            if printed.insert(id.clone()) {
                print_message(&id, &text);
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Run the `send` protocol once: the message to the root, the id it
/// taken printed by the protocol's own client step.
fn run_send(conn: &mut TcpConnection, message: &str) -> Result<(), String> {
    let protocol = send_protocol();
    conn.send_typed(&protocol.name)?;
    let mut console = BufferConsole::new();
    let _raw = protocol.run_client(message, conn, &mut console, &mut NoInput)?;
    for line in console.lines {
        println!("{line}");
    }
    Ok(())
}

/// Run the `poll` protocol once: the root's messages, as the server
/// answered them.
fn run_poll(conn: &mut TcpConnection) -> Result<Vec<Seen>, String> {
    let protocol = poll_protocol();
    conn.send_typed(&protocol.name)?;
    let raw = protocol.run_client(POLL_ARGS, conn, &mut BufferConsole::new(), &mut NoInput)?;
    seen_of(&raw)
}

/// One message as the context renders it: the id's block header, then
/// the text.
fn print_message(id: &str, text: &str) {
    println!("--- {id} ---");
    println!("{text}");
}
