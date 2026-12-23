//! The context store (`docs/design.md`, 2.5): the full text of every message,
//! and what each thread may see of the messages.
//!
//! Both have a file per entry (2.10) and are written whenever they change:
//! a `memory/<ctxid>.txt` when a message is created, a `states/<ctxid>.ctx`
//! when a thread's view changes. `open` reads back what an earlier run left.
//!
//! The store also keeps the two files of a thread's state: the shared source
//! `code.ts` (2.2) and, per thread, `states/<ctxid>.json` (2.8). And it
//! remembers the highest id every thread handed out, so that a thread an
//! earlier run left behind resumes after it (I1).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::context_id::ContextId;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};

/// Where the runtime keeps its files, under the directory it runs in.
pub const RUNTIME_DIR: &str = "agent";
/// The messages' full texts: `<ctxid>.txt`.
pub const MEMORY_DIR: &str = "memory";
/// The threads' states and views: `<ctxid>.json`, `<ctxid>.ctx`.
pub const STATES_DIR: &str = "states";
const MEMORY_SUFFIX: &str = "txt";
const VIEW_SUFFIX: &str = "ctx";
const STATE_SUFFIX: &str = "json";
/// The shared source, under the runtime directory (2.10).
pub const CODE_FILE: &str = "code.ts";
const TEMPORARY_SUFFIX: &str = "tmp";
/// Starts a message's block in a thread's context.
const BLOCK_START: &str = "--- ";
/// Ends a context line in that block, after the context id.
const BLOCK_END: &str = " ---";
/// Marks a block that carries a summary rather than the full text.
const SUMMARY_MARK: &str = " (summary)";
/// The line ending of everything this store writes.
const EOL: &str = "\n";
const DOTTED_NAME_SEPARATOR: char = '.';
const DOT: &str = ".";

/// What one thread sees of one message: the full text, or a summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sight {
    /// The full text.
    Full,
    /// A summary in place of the full text.
    Summary(String),
}

/// One thread's view: the messages it sees, in the order it opened them.
#[derive(Debug, Default)]
struct View {
    order: Vec<String>,
    sights: HashMap<String, Sight>,
}

/// One message of a view file (2.10): `[ctxid, summary]`, with `null`
/// where the thread sees the message in full.
#[derive(Deserialize, Serialize)]
struct Seen(String, Option<String>);

impl View {
    fn set(&mut self, message: &str, sight: Sight) {
        if self.sights.insert(message.to_string(), sight).is_none() {
            self.order.push(message.to_string());
        }
    }

    fn remove(&mut self, message: &str) -> bool {
        self.order.retain(|open| open != message);
        self.sights.remove(message).is_some()
    }

    /// The thread's context: every visible message as a block.
    fn context(&self, messages: &DashMap<String, String>) -> String {
        let mut context = String::new();
        for id in &self.order {
            // a message the store does not hold makes no block: a view may
            // name one — a hand-edited file, a memory file since removed —
            // and the context ignores it
            if !messages.contains_key(id) {
                continue;
            }
            let (mark, text) = match self.summary(id) {
                Some(summary) => (SUMMARY_MARK, summary),
                None => ("", full_text(messages, id)),
            };
            context.push_str(BLOCK_START);
            context.push_str(id);
            context.push_str(mark);
            context.push_str(BLOCK_END);
            context.push_str(EOL);
            context.push_str(&text);
            context.push_str(EOL);
        }
        context
    }

    /// The summary the thread sees `id` by, or `None` when it sees the
    /// full text.
    fn summary(&self, id: &str) -> Option<String> {
        match self.sights.get(id) {
            Some(Sight::Summary(summary)) => Some(summary.clone()),
            Some(Sight::Full) | None => None,
        }
    }

    /// The view file as JSON: every visible message, in the order it was
    /// opened, as `[ctxid, summary]`.
    fn file(&self) -> io::Result<String> {
        let seen: Vec<Seen> = self
            .order
            .iter()
            .map(|id| Seen(id.clone(), self.summary(id)))
            .collect();
        let mut json = serde_json::to_string(&seen)?;
        json.push_str(EOL);
        Ok(json)
    }

    /// The view a view file holds.
    fn read(json: &str) -> io::Result<Self> {
        let seen: Vec<Seen> = serde_json::from_str(json)?;
        let mut view = Self::default();
        for Seen(id, summary) in seen {
            let sight = summary.map_or(Sight::Full, Sight::Summary);
            view.set(&id, sight);
        }
        Ok(view)
    }
}

fn full_text(messages: &DashMap<String, String>, id: &str) -> String {
    messages
        .get(id)
        .map(|text| text.clone())
        .unwrap_or_default()
}

/// The store: the messages, and each thread's view of them.
#[derive(Debug)]
pub struct ContextStore {
    code: PathBuf,
    memory_dir: PathBuf,
    states_dir: PathBuf,
    messages: DashMap<String, String>,
    views: DashMap<String, View>,
    /// Per thread: the highest number it gave a child — a message, or a
    /// thread it spawned.
    last_child: DashMap<String, u64>,
}

impl ContextStore {
    /// Open the store under `root`, reading back what an earlier run left.
    pub fn open(root: &Path) -> io::Result<Self> {
        let memory_dir = root.join(RUNTIME_DIR).join(MEMORY_DIR);
        let states_dir = root.join(RUNTIME_DIR).join(STATES_DIR);
        fs::create_dir_all(&memory_dir)?;
        fs::create_dir_all(&states_dir)?;
        let code = root.join(RUNTIME_DIR).join(CODE_FILE);
        let store = Self {
            code,
            memory_dir,
            states_dir,
            messages: DashMap::new(),
            views: DashMap::new(),
            last_child: DashMap::new(),
        };
        store.read_back()?;
        Ok(store)
    }

    fn read_back(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.memory_dir)? {
            let path = entry?.path();
            if let Some(name) = file_stem(&path, MEMORY_SUFFIX) {
                let text = fs::read_to_string(&path)?;
                self.note_child(&name);
                let _replaced = self.messages.insert(name, text);
            }
        }
        for entry in fs::read_dir(&self.states_dir)? {
            let path = entry?.path();
            if let Some(name) = file_stem(&path, VIEW_SUFFIX) {
                let view = View::read(&fs::read_to_string(&path)?)?;
                self.note_child(&name);
                let _replaced = self.views.insert(name, view);
            }
        }
        Ok(())
    }

    /// Note that `name` is the dotted name of a child: its parent's count of
    /// children is at least that number.
    fn note_child(&self, name: &str) {
        if let Some((parent, number)) = parent_and_number(name) {
            let mut last = self.last_child.entry(parent).or_insert(0);
            if *last < number {
                *last = number;
            }
        }
    }

    /// The names of every thread the store holds a view for.
    pub(crate) fn names(&self) -> Vec<String> {
        self.views.iter().map(|entry| entry.key().clone()).collect()
    }

    /// The highest number `thread` gave a child, as the files record it.
    pub fn last_child(&self, thread: &str) -> Option<u64> {
        self.last_child.get(thread).map(|last| *last)
    }

    /// The shared source (2.10): what `recompile()` compiles.
    pub fn code(&self) -> io::Result<String> {
        fs::read_to_string(&self.code)
    }

    /// The agent's directory — the git repository the recompile's patch
    /// works in (2.10), and the tree a patch must live under. `None` if
    /// the store was built with a code path that has no parent — the
    /// store's own constructors never do.
    pub fn agent_dir(&self) -> Option<&Path> {
        self.code.parent()
    }

    /// Store a thread's state (2.8): `agent/states/<ctxid>.json`.
    pub fn store_state(&self, thread: &str, json: &str) -> io::Result<()> {
        let path = self.states_dir.join(with_suffix(thread, STATE_SUFFIX));
        write_atomically(path, &format!("{json}{EOL}"))
    }

    /// The state an earlier run stored for `thread`; `None` when none did.
    pub fn stored_state(&self, thread: &str) -> io::Result<Option<String>> {
        let path = self.states_dir.join(with_suffix(thread, STATE_SUFFIX));
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A thread joins the store: it sees no message yet.
    pub fn register(&self, thread: &ContextId) -> io::Result<()> {
        let name = thread.to_string();
        // a thread is a child of the thread that spawned it
        self.note_child(&name);
        let view = self.views.entry(name.clone()).or_default();
        self.write_view(&name, &view)
    }

    /// Record `text` as a new message of `thread` and return the message's
    /// context id. The thread sees its own message in full.
    pub fn record(&self, thread: &ContextId, text: &str) -> io::Result<String> {
        let message = thread.new_child();
        let name = message.to_string();
        self.note_child(&name);
        let _replaced = self.messages.insert(name.clone(), text.to_string());
        write_atomically(
            self.memory_dir.join(with_suffix(&name, MEMORY_SUFFIX)),
            text,
        )?;
        self.set_sight(&thread.to_string(), &name, Sight::Full)?;
        Ok(name)
    }

    /// `summarize`: the thread sees the summary in place of the full text.
    pub fn summarize(&self, thread: &str, message: &str, summary: &str) -> io::Result<()> {
        self.known_message(message)?;
        self.set_sight(thread, message, Sight::Summary(summary.to_string()))
    }

    /// `delete`: the message is no longer visible to the thread.
    pub fn delete(&self, thread: &str, message: &str) -> io::Result<()> {
        self.known_message(message)?;
        let mut view = self.view_mut(thread)?;
        let _was_visible = view.remove(message);
        self.write_view(thread, &view)
    }

    /// `unfold`: the thread sees the full text again.
    pub fn unfold(&self, thread: &str, message: &str) -> io::Result<()> {
        self.known_message(message)?;
        self.set_sight(thread, message, Sight::Full)
    }

    /// `send`: the message becomes visible to `thread` — as `summary` when
    /// there is one, else in full.
    pub fn send(&self, message: &str, thread: &str, summary: Option<&str>) -> io::Result<()> {
        self.known_message(message)?;
        let sight = match summary {
            Some(summary) => Sight::Summary(summary.to_string()),
            None => Sight::Full,
        };
        self.set_sight(thread, message, sight)
    }

    /// `get_current_context`: the thread's context.
    pub fn current_context(&self, thread: &str) -> io::Result<String> {
        let view = self
            .views
            .get(thread)
            .ok_or_else(|| unknown_thread(thread))?;
        Ok(view.context(&self.messages))
    }

    /// The messages a thread sees, structured: each its id and the text
    /// its context renders for it (the full text, or a summary where the
    /// thread sees one), in the context's order — the polling view of
    /// 2.11, for a client that tracks what it has printed.
    pub fn messages_of(&self, thread: &str) -> io::Result<Vec<(String, String)>> {
        let view = self
            .views
            .get(thread)
            .ok_or_else(|| unknown_thread(thread))?;
        let mut messages = Vec::new();
        for id in &view.order {
            // a message the store does not hold renders no block; a
            // view may name one — a hand-edited file, a memory file
            // since removed — and the listing skips it, as the context
            // does
            if !self.messages.contains_key(id) {
                continue;
            }
            let text = match view.summary(id) {
                Some(summary) => summary,
                None => full_text(&self.messages, id),
            };
            messages.push((id.clone(), text));
        }
        Ok(messages)
    }

    /// `get_content`: the full text of a message.
    pub fn content(&self, message: &str) -> Option<String> {
        self.messages.get(message).map(|text| text.clone())
    }

    fn view_mut(&self, thread: &str) -> io::Result<dashmap::mapref::one::RefMut<'_, String, View>> {
        self.views
            .get_mut(thread)
            .ok_or_else(|| unknown_thread(thread))
    }

    /// The message the view changes act on, when the store holds it: none
    /// of them may act on — or invent — a message the store does not have.
    fn known_message(&self, message: &str) -> io::Result<()> {
        if self.messages.contains_key(message) {
            Ok(())
        } else {
            Err(unknown_message(message))
        }
    }

    /// Change what `thread` sees of `message`, and write the view file —
    /// under the same hold, so two changes to one view reach the file in
    /// the order they were made.
    fn set_sight(&self, thread: &str, message: &str, sight: Sight) -> io::Result<()> {
        let mut view = self.view_mut(thread)?;
        view.set(message, sight);
        self.write_view(thread, &view)
    }

    fn write_view(&self, thread: &str, view: &View) -> io::Result<()> {
        let path = self.states_dir.join(with_suffix(thread, VIEW_SUFFIX));
        let json = view.file()?;
        write_atomically(path, &json)
    }
}

/// Write `text` to `path` through a temporary file, so a reader never sees
/// half of it.
fn write_atomically(path: PathBuf, text: &str) -> io::Result<()> {
    let temporary = path.with_extension(TEMPORARY_SUFFIX);
    fs::write(&temporary, text)?;
    fs::rename(temporary, path)
}

/// `<name>.<suffix>` — a context id's file name.
fn with_suffix(name: &str, suffix: &str) -> String {
    format!("{name}.{suffix}")
}

/// The context id a file of kind `suffix` holds, when it is one.
fn file_stem(path: &Path, suffix: &str) -> Option<String> {
    if path.extension()?.to_str()? != suffix {
        return None;
    }
    Some(path.file_stem()?.to_str()?.to_string())
}

/// A dotted name split into its parent and its last number: `1.2.3` is
/// child 3 of `1.2`. `None` for a root, or a name that is not dotted numbers.
fn parent_and_number(name: &str) -> Option<(String, u64)> {
    let parts: Vec<&str> = name.split(DOTTED_NAME_SEPARATOR).collect();
    let last = parts.len().checked_sub(1)?;
    let number = parts[last].parse().ok()?;
    Some((parts[..last].join(DOT), number))
}

/// A thread that is not in the store.
fn unknown_thread(thread: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("no such thread: `{thread}`"),
    )
}

/// A message that is not in the store.
fn unknown_message(message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("no such message: `{message}`"),
    )
}
