//! The script-engine host — the implementation of `docs/design.md`.
//!
//! Transitions are script functions and states are script objects, running in
//! an embeddable engine and driven by Rust threads. This crate is built in
//! increments; each module names the section of the design it implements.
//!
//! - [`context`] — the messages, and what each thread may see of them (2.5)
//! - [`context_id`] — the id of a thread and of a message, carried over from the
//!   earlier repository (`servyi/states`)
//! - [`engine`] — the engine, and the host functions the script sees (2.1, 2.6)
//! - [`fs`] — the file API of Node, as the script sees it (2.6, #24)
//! - [`script`] — how a value leaves the script: by name (2.3)
//! - [`llm`] — the LLM a thread asks (2.2, 2.9)
//! - [`recompile`] — the patch mechanics of a recompile (2.7)
//! - [`task`] — the loop of one thread (3)

// The `servyi` tool: the attribute tags this crate's code carries —
// `#[servyi::dependson(..)]` among them — are namespaced under it.
#![feature(register_tool)]
#![register_tool(servyi)]

pub mod context;
pub mod context_id;
pub mod engine;
pub mod fs;
pub mod llm;
pub mod recompile;
pub mod script;
pub mod task;
