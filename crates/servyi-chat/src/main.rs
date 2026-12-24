//! The `servyi-chat` client: connects to the `servyi` server. The
//! command surface is ONE surface — the protocols': the framework's
//! clap tree builds the CLI from them (`send <message>`, `poll`),
//! the TUI's prompt carries the same names, and no command at all
//! enters the TUI — the log, the input line, the scrollbar, over
//! the framework's connection-generic TUI (servatui #11, ruled
//! 2026-12-24). The `send` command keeps its background: `poll` once
//! a second, all received messages enumerated, the unseen ones
//! printed (design 2.11, ruled 2026-12-23).

use std::collections::HashSet;
use std::net::IpAddr;

use clap::Arg;
use servyi::Seen;
use servyi::{poll_protocol, protocols, seen_of, TcpConnection, CHAT_IP, SEND_COMMAND};
use servyi_servatui::{BufferConsole, NoInput, TypedConnection as _};

/// The poll command's argument: none.
const POLL_ARGS: &str = "";
/// The exit code of a failed run.
const EXIT_FAILURE: i32 = 1;

/// How often the tail polls the context: one second.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// The chat's own name, as the tree's top command.
const BINARY_NAME: &str = "servyi-chat";
/// The chat's one-line about.
const ABOUT: &str = "Talk to a servyi agent";
/// The chat's option for the server's address.
const IP_ARG: &str = "ip";
/// The chat's option for the server's port.
const PORT_ARG: &str = "port";
/// The port option's default, as clap holds defaults — the same
/// number DEFAULT_PORT names, spelled for the option's raw string.
const DEFAULT_PORT_STR: &str = "7331";

fn main() {
    let protocols = protocols();
    // the one command surface: the framework's tree over the
    // protocols, the chat's own options at the top
    let tree = servyi_servatui::cli::clap_tree(chat_options(), &protocols);
    let matches = tree.get_matches();
    let ip = *matches
        .get_one::<IpAddr>(IP_ARG)
        .expect("the tree's default stands");
    let port = *matches
        .get_one::<u16>(PORT_ARG)
        .expect("the tree's default stands");
    let failed = match matches.subcommand() {
        // no command: the TUI
        None => {
            servyi_servatui::tui::run_tui_with_connector(connect_to(ip, port), &protocols).err()
        }
        // a protocol command: run it once, its own rendering on the
        // console — and the send keeps its background behind it
        Some((name, sub)) => {
            let protocol = protocols
                .iter()
                .find(|p| p.name == name)
                .expect("the tree only offers the protocols");
            let args = servyi_servatui::cli::args_string(&protocol.clap_args, sub);
            (|| {
                run_once(protocol, &args, ip, port)?;
                if name == SEND_COMMAND {
                    watch(ip, port)?;
                }
                Ok(())
            })()
            .err()
        }
    };
    if let Some(failed) = failed {
        eprintln!("{failed}");
        std::process::exit(EXIT_FAILURE);
    }
}

/// The chat's own options: the server's address and port, the
/// address the loopback by default — where the server the chat talks
/// to runs beside it.
fn chat_options() -> clap::Command {
    clap::Command::new(BINARY_NAME)
        .about(ABOUT)
        .arg(
            Arg::new(IP_ARG)
                .long(IP_ARG)
                .default_value(CHAT_IP)
                .value_parser(clap::value_parser!(IpAddr)),
        )
        .arg(
            Arg::new(PORT_ARG)
                .long(PORT_ARG)
                .default_value(DEFAULT_PORT_STR)
                .value_parser(clap::value_parser!(u16)),
        )
}

/// Run one protocol command once: the message out on one connection,
/// the answer's rendering on the console.
fn run_once(
    protocol: &servyi_servatui::Protocol,
    args: &str,
    ip: IpAddr,
    port: u16,
) -> Result<(), String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    conn.send_typed(&protocol.name)?;
    let mut console = BufferConsole::new();
    let _raw = protocol.run_client(args, &mut conn, &mut console, &mut NoInput)?;
    for line in console.lines {
        println!("{line}");
    }
    Ok(())
}

/// How the TUI opens the connection a command runs on: one TCP
/// connection per command, at the server the chat talks to.
fn connect_to(ip: IpAddr, port: u16) -> servyi_servatui::tui::Connector<'static> {
    let silent = port.wrapping_add(1);
    Box::new(move || {
        TcpConnection::connect(ip, silent)
            .map(|conn| Box::new(conn) as Box<dyn servyi_servatui::RawConnection>)
    })
}

/// One `get_context`: a connection, the poll, the messages the server
/// answered — the root's whole context.
fn get_context(ip: IpAddr, port: u16) -> Result<Vec<Seen>, String> {
    let mut conn = TcpConnection::connect(ip, port)?;
    run_poll(&mut conn)
}

/// The background: the chat keeps running, `get_context` periodically
/// — once a second, every received message enumerated, the unseen
/// ones printed (ruled 2026-12-23). Returns when a `get_context`
/// fails; between them it sleeps.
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
