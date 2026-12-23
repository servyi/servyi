//! The `servyi-chat` client: connects to the `servyi` server and
//! has `send` — a message to the root subagent (ctxid 0), with the
//! background behind it: `get_context` once a second, all received
//! messages enumerated, the unseen ones printed (design 2.11, ruled
//! 2026-12-23) — and `get-context` — the whole context printed once,
//! and exit, its name clap's own spelling.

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
        Command::Send { message } => send_and_watch(arguments.ip, arguments.port, &message).err(),
        Command::GetContext => print_context(arguments.ip, arguments.port).err(),
    };
    if let Some(failed) = failed {
        eprintln!("{failed}");
        std::process::exit(EXIT_FAILURE);
    }
}

/// The `get_context` command: the root's whole context, as the server
/// answered it, printed once — every message, in the context's order.
fn print_context(ip: IpAddr, port: u16) -> Result<(), String> {
    for Seen { id, text } in get_context(ip, port)? {
        print_message(&id, &text);
    }
    Ok(())
}

/// One `get_context`: a connection, the poll, the messages the server
/// answered — the root's whole context.
fn get_context(ip: IpAddr, port: u16) -> Result<Vec<Seen>, String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    run_poll(&mut conn)
}

/// The send, then the background: the message goes out, and the chat
/// keeps running, `get_context` periodically in the background, every
/// received message enumerated, the unseen ones printed (ruled
/// 2026-12-23). Returns when a `get_context` fails; between them it
/// sleeps.
fn send_and_watch(ip: IpAddr, port: u16, message: &str) -> Result<(), String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    run_send(&mut conn, message)?;
    watch(ip, port)
}

/// The background: `get_context` once a second, all the received
/// messages enumerated, the unseen ones printed — each tracked, so
/// each prints once.
fn watch(ip: IpAddr, port: u16) -> Result<(), String> {
    let mut printed = HashSet::new();
    loop {
        // one command per connection, as the framework serves it
        for Seen { id, text } in get_context(ip, port)? {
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
