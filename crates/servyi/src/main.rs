//! The `servyi` server's entry: the agent folder in the cwd, the
//! loopback by default, the protocols served over TCP (design 2.11).

use std::net::IpAddr;
use std::path::PathBuf;

use clap::Parser;
use servyi::{serve, AGENT_DIR, DEFAULT_IP, DEFAULT_PORT};

/// The exit code of a failed start.
const EXIT_FAILURE: i32 = 1;

/// The server of a servyi agent: makes its agent folder, ensures its
/// git repository, and serves the chat protocols over TCP.
#[derive(Parser)]
#[command(name = "servyi", about = "The servyi agent server")]
struct Arguments {
    /// Where the agent folder sits; the default is `agent` in the cwd.
    #[arg(long)]
    agent: Option<PathBuf>,
    /// The address to listen on; the default is the loopback. Inside a
    /// container: `0.0.0.0`, the address the chat reaches from
    /// outside.
    #[arg(long, default_value = DEFAULT_IP)]
    ip: IpAddr,
    /// The servex service's base URL — the LLM the server will ask.
    /// `SERVYI_LLM_BASE` is the fallback.
    #[arg(long, env = "SERVYI_LLM_BASE")]
    llm: Option<String>,
    /// The model the LLM is asked for. `SERVYI_LLM_MODEL` is the
    /// fallback.
    #[arg(long, env = "SERVYI_LLM_MODEL")]
    model: Option<String>,
}

fn main() {
    let arguments = Arguments::parse();
    let agent = arguments
        .agent
        .map(|path| {
            std::env::current_dir()
                .expect("the working directory is known")
                .join(path)
        })
        .unwrap_or_else(|| {
            std::env::current_dir()
                .expect("the working directory is known")
                .join(AGENT_DIR)
        });
    // the LLM comes whole or not at all: a model without the service's
    // address names nothing
    let llm = match (arguments.llm, arguments.model) {
        (Some(base), Some(model)) => Some(servyi_runtime::llm::ChatConfig::new(&base, &model)),
        (None, None) => None,
        (Some(_), None) | (None, Some(_)) => {
            eprintln!("the LLM comes whole: --llm and --model together, or neither");
            std::process::exit(EXIT_FAILURE);
        }
    };
    match serve(arguments.ip, DEFAULT_PORT, &agent, llm) {
        Ok(bound) => {
            println!("serving on {}:{}", bound.ip, bound.port);
            println!("the agent folder: {}", bound.agent.display());
            // the server runs on its own thread; hold this one for it
            loop {
                std::thread::park();
            }
        }
        Err(failed) => {
            eprintln!("the server could not start: {failed}");
            std::process::exit(EXIT_FAILURE);
        }
    }
}
