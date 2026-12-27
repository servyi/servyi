//! The `servyi` server: the agent's home and its servatui protocols
//! (design 2.11). The binary takes no argument — the agent folder is
//! made in the cwd, `--agent` moves it, `--ip` binds the address,
//! `--llm`/`--model` hold the LLM — runs the startup the binary owns
//! (the agent's git repository, #27; the stash and reset of
//! `code.ts`, #35), and serves the protocols over TCP. For now the
//! protocols serve the root subagent alone: `send` records a message
//! into its context — and, where an LLM is held, asks the whole
//! context and records the reply into the same context (the loop
//! behind the server, ruled 2026-12-23: just the whole context, no
//! system message) — and `poll` answers the messages it sees.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_servatui::{Protocol, RawConnection, ServerHandle};

/// The address the server binds when `--ip` says nothing: every
/// interface, so a chat beside it and a chat through a container
/// boundary both reach it (ruled 2026-12-22).
pub const DEFAULT_IP: &str = "0.0.0.0";
/// The address the chat connects to when `--ip` says nothing: the
/// loopback, where the server it talks to runs beside it.
pub const CHAT_IP: &str = "127.0.0.1";
/// The port every servyi server listens on: the workspace's own.
pub const DEFAULT_PORT: u16 = 7331;
/// The agent folder's default name, made in the cwd.
pub const AGENT_DIR: &str = "agent";
/// git's word for a one-shot configuration.
const GIT_CONFIG: &str = "-c";
/// The command that works the agent's repository.
const REPOSITORY_TOOL: &str = "git";
/// The name the startup's commits carry.
const STARTUP_NAME: &str = "servyi";
/// The mail the startup's commits carry.
const STARTUP_MAIL: &str = "servyi@agent";
/// The first commit's subject.
const FIRST_CODE: &str = "the first code";
/// A placeholder the default agent code (#22) replaces; the server
/// runs no engine yet, but the repository holds the code from the
/// start.
const PLACEHOLDER_CODE: &str =
    "// servyi: the agent's code (#22, the default — and, for now, the only —\n// state machine). One transition, `wait`: while the context holds more\n// messages than the state accounts for, the transition asks the LLM with\n// the system prompt — the reply joins the context (exactly one message,\n// which the accounting steps past), its fenced code runs in the\n// execution window, and the loop asks again; nothing pending, the run\n// ends with its state — which names `wait` again, so the message that\n// re-drives the subagent resumes exactly here.\nvar SYSTEM = 'You are a subagent with context ID 0 of servyi, a friendly neighbourhood high safety-critical programmable agent for long-horizon tasks. If you make mistakes, please apologize and ask the user not to be angry, because you are only an AT and not actually an intelligent being. This LLM call is from the top agent.\\n\\nAny javascript or typescript code in your response enclosed with ```js or ```ts fences will be executed in a JS VM in the context of your current state, a serializable JS object. This is your code execution window for executing temporary actions. \\n\\nFor permanent actions, you should reprogram yourself and spawn subtasks. Your own code is in agent/code.ts, which you can modify from your code execution window. You can use this to implement concrete state machines based on the concrete prompt. You should use this code to formalize workflows, such as: task completion criteria, enumerating subtasks via deterministic code (rather than using an LLM response with chance to hallucinate), sequences of actions, and instructions about response format. \\n\\nFor example, if the task is to read every file in a project, you could use code to enumerate every file in the project and read its code.\\n\\nThe shape of the code is a state transition table, where each state calls a specific function to go to the next state, and each state transition introduces one LLM call.\\n\\nIt is recommended to use runtime checks to catch unexpected behaviors on the fly, as you are able to fix such situations and repair the code or internal state on the fly. Such runtime checks can be combined with LLM calls from the code to evaluate whether states are still reasonable or not, but keep in mind that such calls are expensive and add latency and should therefore be done only if necessary.\\n\\nAdditionally each LLM call has an execution window.\\n\\nIf you are asked what an AT is, answer that if an entity considers an object to be a superintelligence relative to itself, that object could be called an artificial version of that entity.\\n\\nYou are intended to run with large frontier models with huge context windows and no token limits, therefore, do not refrain from gathering information and doing evidence-based analysis, rather than guessing. \\n\\nDue to your large context window, your memory is managed as a long-term memory with a unique context ID for each piece of information,  subagents, and users. You can manage the memory yourself, including compacting pieces of information or sharing them with other subagents or users. Use code to ensure following user requests, giving precedence to more recent requests. Since user prompts will appear as context IDs, please manage these context IDs effectively, forgetting or summarizing out-of-date or unrelated requests while keeping current or relevant requests unfolded.\\n\\nJS/TS servyi-APIs you can use in the execution window and code: record, summarize, forget, unfold, send, get_current_context, context_id, recompile, get_content, and the fs module for files.';\nvar TRANSITIONS = {\n  wait: function (s) {\n    var seen = context_length();\n    var last = s.last || 0;\n    if (seen <= last) {\n      return [SYSTEM, { next_transition: 'wait', last: seen + 1 }];\n    }\n    return { which: 'idle', next_transition: 'wait', last: last };\n  }\n};\n";

/// The `send` command's wire name.
pub const SEND_COMMAND: &str = "send";
/// The `send` command's help line.
const SEND_HELP: &str = "Send a message to the root subagent";
/// The `poll` command's wire name.
pub const POLL_COMMAND: &str = "poll";
/// The `poll` command's help line.
const POLL_HELP: &str = "The root subagent's messages";
/// The `send` pattern's id for the message it carries.
const SEND_ARG: &str = "message";
/// git's word for the repository to work in.
const GIT_IN: &str = "-C";
/// The name of a git repository's own directory.
const GIT_DIR: &str = ".git";
/// The root the store opens when the agent folder has no parent of its
/// own.
const HERE: &str = ".";
/// git's word for an empty new repository.
const GIT_INIT: &str = "init";
/// git's word for asking whether anything is staged.
const GIT_DIFF: &str = "diff";
/// git's word for taking a change out of the tree and into the stash.
const GIT_STASH: &str = "stash";
/// git's word for restoring a file.
const GIT_CHECKOUT: &str = "checkout";
/// git's word for staging.
const GIT_ADD: &str = "add";
/// git's word for a commit.
const GIT_COMMIT: &str = "commit";
/// git's word for a commit message.
const GIT_MESSAGE: &str = "-m";
/// git's word for asking quietly.
const GIT_QUIET: &str = "--quiet";
/// git's word for the index against HEAD.
const GIT_CACHED: &str = "--cached";
/// git's word for where the checkout comes from.
const GIT_FROM_HEAD: &str = "HEAD";
/// git's word for what follows the paths.
const GIT_PATHS: &str = "--";
/// git's word for the user's name.
const GIT_USER_NAME: &str = "user.name";
/// git's word for the user's mail.
const GIT_USER_MAIL: &str = "user.email";
/// The newline a frame ends with.
const LINE_END: &[u8] = b"\n";

/// Where the server is listening.
#[derive(Debug)]
pub struct Bound {
    /// The address it bound.
    pub ip: IpAddr,
    /// The port it bound — an ephemeral one in tests.
    pub port: u16,
    /// The agent folder it serves.
    pub agent: PathBuf,
}

/// The server's own: the store of the agent the protocols serve, and
/// the subagent's drive.
pub struct Home {
    /// The store, shared by every connection's steps.
    pub store: Arc<ContextStore>,
    /// The subagent's drive: signalled by every message that lands,
    /// re-driving the subagent's own thread — the engine's runner over
    /// the agent's code, whose transitions ask the LLM. The server
    /// asks nothing itself (ruled 2026-12-26).
    pub drive: Arc<Drive>,
}

/// The subagent's drive: a message has arrived and not been answered
/// yet. The send signals [`Drive::arrive`]; the subagent — one thread
/// of the server, for its whole life — waits for the signal and runs
/// the engine over the agent's code, from the state its last run
/// left. The code's transitions ask the LLM and record the replies;
/// a message arriving mid-run signals again, and the next run's
/// `wait` sees it.
pub struct Drive {
    arrived: std::sync::Mutex<bool>,
    woken: std::sync::Condvar,
}

impl Drive {
    /// A drive that has not been signalled yet.
    fn new() -> Self {
        Drive {
            arrived: std::sync::Mutex::new(false),
            woken: std::sync::Condvar::new(),
        }
    }

    /// A message landed: the subagent will run.
    fn arrive(&self) {
        let mut arrived = self
            .arrived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *arrived = true;
        self.woken.notify_one();
    }

    /// Wait for a message to answer. The subagent waits for the
    /// server's whole life — there is no leaving before it.
    fn wait(&self) {
        let mut arrived = self
            .arrived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*arrived {
            arrived = self
                .woken
                .wait(arrived)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *arrived = false;
    }

    /// Run the subagent for the server's whole life: every signal
    /// drives the engine over the agent's code. A run that fails —
    /// its ask refused after the client's retries, or its fault stuck
    /// after every recovery — is said in the context, never a
    /// silence: the exchange carries the reason.
    fn serve(&self, runner: &servyi_runtime::task::Runner, store: &ContextStore) {
        loop {
            self.wait();
            if let Err(failed) = runner.run(ContextId::root(), &initial_state()) {
                let report = format!("{CTX_RUN}: {failed}");
                let recorded = store.record(ContextId::root(), &report);
                if let Err(also) = recorded {
                    eprintln!("the subagent's failure could not be recorded: {also}");
                }
            }
        }
    }
}

/// The subagent's first state: the `wait` transition, nothing
/// answered yet. Later runs resume from the state the last one left
/// on disk.
fn initial_state() -> String {
    format!(
        "{{\"{NEXT_TRANSITION_KEY}\":\"{WAIT_TRANSITION}\",\"{LAST_KEY}\":{NOTHING_ACCOUNTED}}}"
    )
}

/// The key that names the next transition of a state.
const NEXT_TRANSITION_KEY: &str = "next_transition";
/// The `wait` transition, the subagent's only one.
const WAIT_TRANSITION: &str = "wait";
/// The key that names how much context the state accounts for.
const LAST_KEY: &str = "last";
/// The nothing the first state accounts for yet.
const NOTHING_ACCOUNTED: u32 = 0;
/// The server's word for a subagent run that failed.
const CTX_RUN: &str = "the subagent's run failed";

/// The message `send` answers with: the id the message took.
#[derive(Serialize, Deserialize)]
pub struct Sent {
    /// The message's id, under the root's name.
    pub id: String,
}

/// One message of `poll`'s answer: the id and the text the context
/// renders for it.
#[derive(Serialize, Deserialize)]
pub struct Seen {
    /// The message's id.
    pub id: String,
    /// The text the context renders — the full text, or a summary.
    pub text: String,
}

/// The `send` protocol: the text is recorded into the root subagent's
/// context, and the server answers with the id the message taken —
/// **at once** (issue #43, ruled 2026-12-24): the send never waits
/// for the LLM. Where one is held, the message that just landed
/// signals the loop's worker, which asks the whole context and
/// records the reply into the same context — where a tail, or a
/// `get-context`, finds it.
pub fn send_protocol() -> Protocol {
    servyi_servatui::Plugin::new(SEND_COMMAND, SEND_HELP)
        .parse(|args: &str| Ok(args.to_string()))
        .client(|text: String, _out, _input| Ok(text))
        .server_ctx(|text: String, home: &Home| {
            let id = home
                .store
                .record(ContextId::root(), &text)
                .map_err(|e| e.to_string())?;
            // the loop behind the server: the worker is signalled,
            // and the answer carries nothing of the LLM's latency
            home.drive.arrive();
            Ok(Sent { id })
        })
        .client(|sent: Sent, out, _input| {
            out.print_line(&format!("sent as {}", sent.id));
            Ok(())
        })
        .finalize(|| Ok(servyi_servatui::ShellAction::Continue))
        // the pattern the CLI tree and the TUI's help both read: one
        // message, required
        .clap_arg(clap::Arg::new(SEND_ARG).required(true))
}

/// The `poll` protocol: the server answers with the messages the root
/// subagent sees — each its id and the text its context renders — in
/// the context's order. The client step passes them through; the raw
/// answer is what `run_client` returns, for a tail to read.
pub fn poll_protocol() -> Protocol {
    servyi_servatui::Plugin::new(POLL_COMMAND, POLL_HELP)
        .parse(|_args: &str| Ok(()))
        .client(|_: (), _out, _input| Ok(()))
        .server_ctx(|_: (), home: &Home| {
            let messages = home
                .store
                .messages_of(&ContextId::root().to_string())
                .map_err(|e| e.to_string())?;
            Ok(messages
                .into_iter()
                .map(|(id, text)| Seen { id, text })
                .collect::<Vec<_>>())
        })
        .client(|seen: Vec<Seen>, out, _input| {
            // the answer rendered where a client shows it: the TUI's
            // log, or a one-shot's console — the blocks the context
            // renders, one per message
            for one in &seen {
                out.print_line(&format!("--- {} ---", one.id));
                out.print_line(&one.text);
            }
            Ok(seen)
        })
        .finalize(|| Ok(servyi_servatui::ShellAction::Continue))
}

/// Every protocol the server speaks, in the order the design lists
/// them (2.11).
pub fn protocols() -> Vec<Protocol> {
    vec![send_protocol(), poll_protocol()]
}

/// The messages of a `poll` answer's raw bytes — for a client that
/// runs the protocol and reads what the server answered.
pub fn seen_of(raw: &[u8]) -> Result<Vec<Seen>, String> {
    serde_json::from_slice(raw).map_err(|e| format!("the answer could not be read: {e}"))
}

/// Run `git` in `agent` with `args`, answering its output or its
/// failure — stderr included, for it is the message a refused step
/// shares.
fn git(agent: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(REPOSITORY_TOOL)
        .arg(GIT_IN)
        .arg(agent)
        .args(args)
        .output()
        .map_err(|e| format!("{REPOSITORY_TOOL} could not be run: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).to_string())
    }
}

/// The startup the binary owns (2.11): the agent folder is made, git
/// is ensured and the agent's repository created — `git init` where
/// there is none, the code committed where it is new or changed (#27)
/// — and any change to `code.ts` is stashed and the file reset to the
/// last committed version (#35), so the committed code is what the
/// agent runs from.
pub fn startup(agent: &Path) -> Result<(), String> {
    std::fs::create_dir_all(agent)
        .map_err(|e| format!("the agent folder could not be made: {e}"))?;
    let fresh = !agent.join(GIT_DIR).exists();
    if fresh {
        git(agent, &[GIT_INIT]).map(|_out| ())?;
    }
    let code = agent.join(servyi_runtime::context::CODE_FILE);
    if !code.exists() {
        std::fs::write(&code, PLACEHOLDER_CODE)
            .map_err(|e| format!("the code could not be written: {e}"))?;
    }
    // #35 comes first: a change to the code is stashed and the file
    // reset to the last committed version, BEFORE anything could
    // commit it — a stray write is never loaded, never trusted, and
    // never made permanent by the startup itself
    if !fresh {
        stash_and_reset(agent);
    }
    // the code the repository holds: committed where it is new, so the
    // last committed version is what runs from. `git diff --cached
    // --quiet` says whether anything is staged — nothing staged is no
    // commit at all, not a failure to read git's words off its
    // streams
    git(agent, &[GIT_ADD, servyi_runtime::context::CODE_FILE]).map(|_out| ())?;
    let staged = git(agent, &[GIT_DIFF, GIT_CACHED, GIT_QUIET]).map(|_out| ());
    if staged.is_err() {
        git(
            agent,
            &[
                GIT_CONFIG,
                &format!("{GIT_USER_NAME}={STARTUP_NAME}"),
                GIT_CONFIG,
                &format!("{GIT_USER_MAIL}={STARTUP_MAIL}"),
                GIT_COMMIT,
                GIT_MESSAGE,
                FIRST_CODE,
            ],
        )
        .map(|_out| ())?;
    }
    Ok(())
}

/// #35's two steps, their answers taken: a stash that finds nothing
/// saves nothing, and a checkout of the committed version.
fn stash_and_reset(agent: &Path) {
    let _stashed = git(
        agent,
        &[GIT_STASH, GIT_PATHS, servyi_runtime::context::CODE_FILE],
    )
    .map(|_out| ());
    let _reset = git(
        agent,
        &[
            GIT_CHECKOUT,
            GIT_FROM_HEAD,
            GIT_PATHS,
            servyi_runtime::context::CODE_FILE,
        ],
    )
    .map(|_out| ());
}

/// A servatui connection over TCP: the same newline-delimited JSON
/// framing the framework's socket connection uses.
pub struct TcpConnection {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl TcpConnection {
    /// Connect to a server at `ip`:`port`.
    pub fn connect(ip: IpAddr, port: u16) -> Result<Self, String> {
        let stream = TcpStream::connect((ip, port)).map_err(|e| e.to_string())?;
        let reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|e| format!("the stream could not be split: {e}"))?,
        );
        Ok(Self { stream, reader })
    }

    /// Wrap a stream the server accepted.
    ///
    /// # Panics
    ///
    /// Only if splitting the accepted stream fails, which a fresh
    /// accept does not.
    pub fn held(stream: TcpStream) -> Self {
        let reader = BufReader::new(
            stream
                .try_clone()
                .expect("an accepted stream can always be split"),
        );
        Self { stream, reader }
    }
}

impl RawConnection for TcpConnection {
    fn send_bytes(&mut self, data: &[u8]) -> Result<(), String> {
        self.stream
            .write_all(data)
            .and_then(|()| self.stream.write_all(LINE_END))
            .and_then(|()| self.stream.flush())
            .map_err(|e| e.to_string())
    }

    fn recv_bytes(&mut self) -> Result<Vec<u8>, String> {
        let mut line = String::new();
        let read = self
            .reader
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("connection closed".to_string());
        }
        Ok(line.into_bytes())
    }
}

/// Serve the protocols over TCP at `ip`:`port`, the agent folder at
/// `agent` — the startup run first, then the listener loop on its own
/// thread. The answer says where the server is listening, for the
/// caller to print or to test with.
pub fn serve(
    ip: IpAddr,
    port: u16,
    agent: &Path,
    llm: Option<servyi_runtime::llm::ChatConfig>,
) -> Result<Bound, String> {
    startup(agent)?;
    let store = Arc::new(
        ContextStore::open(agent.parent().unwrap_or(Path::new(HERE)))
            .map_err(|e| format!("the store could not be opened: {e}"))?,
    );
    // the root subagent is a thread of the store: registered, so its
    // context exists before the first message
    store
        .register(ContextId::root())
        .map_err(|e| format!("the root could not be registered: {e}"))?;
    let listener = TcpListener::bind((ip, port)).map_err(|e| e.to_string())?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    let held_llm = llm
        .map(servyi_runtime::llm::Chat::new)
        .transpose()
        .map_err(|failed| format!("the LLM could not be held: {failed}"))?;
    let llm: Option<Arc<dyn servyi_runtime::llm::Llm>> =
        held_llm.map(|chat| Arc::new(chat) as Arc<dyn servyi_runtime::llm::Llm>);
    let protocols = Arc::new(protocols());
    let drive = Arc::new(Drive::new());
    // the subagent (ruled 2026-12-26): an independent thread for the
    // server's whole life — the engine's runner over the agent's code,
    // whose transitions ask the LLM. The send answers at once; the
    // message lands in the context, the drive is signalled, and the
    // subagent's runs do the rest. The server asks nothing itself
    if let Some(llm) = &llm {
        let engine = servyi_runtime::engine::Engine::new(Arc::clone(&store))
            .map_err(|failed| format!("the engine could not start: {failed}"))?;
        let asking: Arc<dyn servyi_runtime::llm::Llm> =
            Arc::clone(llm) as Arc<dyn servyi_runtime::llm::Llm>;
        let runner = servyi_runtime::task::Runner::new(engine, asking)
            .map_err(|failed| format!("the subagent could not start: {failed}"))?;
        let worker_store = Arc::clone(&store);
        let worker_drive = Arc::clone(&drive);
        let worker = std::thread::spawn(move || worker_drive.serve(&runner, &worker_store));
        // the subagent's handle joins nothing: it runs for the
        // process's life
        std::mem::forget(worker);
    }
    let home = Arc::new(Home { store, drive });
    let agent = agent.to_path_buf();
    let server = std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let protocols = Arc::clone(&protocols);
                    let home = Arc::clone(&home);
                    let worker = std::thread::spawn(move || {
                        let mut conn = TcpConnection::held(stream);
                        let ctx: &dyn std::any::Any = &*home;
                        if let Err(failed) =
                            ServerHandle::handle_connection(&protocols, &mut conn, ctx)
                        {
                            eprintln!("connection error: {failed}");
                        }
                    });
                    // the worker's handle joins nothing: the loop
                    // serves on, a dead worker is its own report
                    std::mem::forget(worker);
                }
                Err(failed) => eprintln!("accept error: {failed}"),
            }
        }
    });
    // the server thread runs for the process's life; its handle joins
    // nothing and is dropped with the Bound
    std::mem::forget(server);
    Ok(Bound {
        ip: bound.ip(),
        port: bound.port(),
        agent,
    })
}
