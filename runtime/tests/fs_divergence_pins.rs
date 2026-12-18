//! The divergence pins (the mirroring law, M35): every place this
//! runtime's answer differs from Node's — kept, because Node aborts
//! there and this runtime must not, or fixed, now mirrored — runs
//! Node first: Node crashes and no comparison happens, the pin
//! asserting only that this runtime also runs without dying; Node
//! answers and the answer must be the same, so a change in Node
//! turns the pin red and this runtime follows.
//
// The script sources below are test data; they are the one class the
// inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::path::{Path, PathBuf};
use std::process::Command;

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::{Engine, Session};

/// Where the pin scripts live, beside this file.
const PIN_SCRIPTS_DIR: &str = "tests/fs_divergence_pins";

/// Whether the node at hand reports its own copy refusals with the
/// errno, the syscall and the path: node 18.19.1's JavaScript throws
/// them so, the checks node 24 moved into C++ throw them bare. The
/// pins compare the whole shape only where the node at hand reports
/// it (M36).
fn node_reports_copy_errno() -> bool {
    let held = tempfile::tempdir().expect("the probe's directory");
    let dir = held.path().join("d");
    std::fs::create_dir_all(&dir).expect("the probe's directory is made");
    let source = held.path().join("f");
    std::fs::write(&source, b"x").expect("the probe's file is written");
    let script = "const fs = require('fs'); \
const root = process.argv[1]; \
try { fs.cpSync(root + '/f', root + '/d'); } \
catch (e) { \
  process.stdout.write(\
    e.errno === undefined || e.syscall === undefined || \
    e.path === undefined ? 'bare' : 'full'); \
}";
    let run = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(held.path())
        .output()
        .expect("node runs the probe");
    assert!(run.status.success(), "node refused the probe");
    String::from_utf8_lossy(&run.stdout).trim() == "full"
}

/// The prologue both sides run: the pin's scratch root, the results
/// channel, and whether the node at hand reports its copy refusals'
/// own shape — the pins compare the whole shape only where it does.
fn prologue(root: &Path, copy_errno: bool) -> String {
    format!(
        "var root = {root:?};\n\
         var results = [];\n\
         var nodeReportsCopyErrno = {copy_errno};\n\
         function out(line) {{ results.push('' + line); }}\n"
    )
}

/// Run one pin script under Node; `None` is Node crashing, `Some` is
/// the lines it printed.
fn node_answer(name: &str, root: &Path, copy_errno: bool) -> Option<Vec<String>> {
    let script = std::fs::read_to_string(pin_path(name)).expect("the pin script is read");
    let driver = root.parent().expect("a parent").join("driver.js");
    std::fs::write(
        &driver,
        format!(
            "var fs = require('fs');\n{}\n{}\nconsole.log(results.join('\\n'));",
            prologue(root, copy_errno),
            script
        ),
    )
    .expect("the driver is written");
    let run = Command::new("node")
        .arg(&driver)
        .output()
        .expect("node runs (the pins need it on PATH)");
    if !run.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&run.stdout)
            .lines()
            .map(|line| line.to_string())
            .collect(),
    )
}

/// Run one pin script under this engine.
fn our_answer(name: &str, root: &Path, copy_errno: bool) -> Vec<String> {
    let script = std::fs::read_to_string(pin_path(name)).expect("the pin script is read");
    let agent = root.parent().expect("a parent").join("agent");
    std::fs::create_dir_all(&agent).expect("the agent directory");
    std::fs::write(agent.join("code.ts"), "var TRANSITIONS = {};").expect("the code is written");
    let store = std::sync::Arc::new(
        ContextStore::open(root.parent().expect("a parent")).expect("the store"),
    );
    let engine = Engine::new(store).expect("the engine");
    let ctx = ContextId::root().new_child();
    let mut session: Session = engine.attach(ctx).expect("the session");
    let ran = session.eval(&format!(
        "{}\n{}\nglobalThis.out = results.join('\\n');",
        prologue(root, copy_errno),
        script
    ));
    assert!(ran.is_ok(), "the pin {name} itself failed here: {ran:?}");
    session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the pin answered")
        .lines()
        .map(|line| line.to_string())
        .collect()
}

fn pin_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(PIN_SCRIPTS_DIR)
        .join(format!("{name}.js"))
}

/// A pin may declare the node its spec answers at or above — the
/// marker below in its source — for the places the generations
/// disagree: the most up-to-date node is the spec there (ruled
/// 2026-12-18), and a node older than the spec is not compared with;
/// the pin still runs this runtime, for its survival must hold
/// everywhere. The one floor the pins carry today is 24's.
const SPEC_FLOOR_MARKER: &str = "requires-node-24+";
const SPEC_FLOOR_MAJOR: u32 = 24;

#[test]
fn every_pin_matches_node_or_node_crashes() {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .expect("node is on PATH (the pins need it)");
    assert!(node.status.success(), "node --version failed");
    // the node at hand's major: the pins that name a spec floor compare
    // only where this node is at it
    let first_dot = node.stdout.iter().position(|byte| *byte == b'.');
    let node_major = node
        .stdout
        .get(1..first_dot.unwrap_or_default())
        .and_then(|digits| std::str::from_utf8(digits).ok())
        .and_then(|major| major.parse::<u32>().ok())
        .unwrap_or_default();

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(PIN_SCRIPTS_DIR);
    let mut pins = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("the pin directory") {
        let path = entry.expect("a pin entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("js") {
            pins.push(
                path.file_stem()
                    .expect("a pin name")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    pins.sort();
    assert!(!pins.is_empty(), "no pins in {}", dir.display());

    let copy_errno = node_reports_copy_errno();
    for name in pins {
        let node_dir = tempfile::tempdir().expect("node's scratch");
        let our_dir = tempfile::tempdir().expect("the engine's scratch");
        let node_root = node_dir.path().join("root");
        let our_root = our_dir.path().join("root");
        std::fs::create_dir_all(&node_root).expect("node's scratch is made");
        std::fs::create_dir_all(&our_root).expect("the engine's scratch is made");

        let script = std::fs::read_to_string(pin_path(&name)).expect("the pin script is read");
        let below_floor = script.contains(SPEC_FLOOR_MARKER) && node_major < SPEC_FLOOR_MAJOR;
        if below_floor {
            // the node at hand is older than the pin's spec: its answer
            // is the outdated behavior and is not compared with. The
            // runtime still runs — surviving the pin is the part that
            // must hold everywhere
            let _answered = our_answer(&name, &our_root, copy_errno);
            println!("the pin {name}: below its spec floor, this runtime alone ran");
            continue;
        }
        match node_answer(&name, &node_root, copy_errno) {
            // Node ran without dying: the answers must be the same
            Some(expected) => {
                let answered = our_answer(&name, &our_root, copy_errno);
                assert_eq!(
                    expected, answered,
                    "the pin {name}: this runtime's answer differs from Node's"
                );
            }
            // Node crashed: this runtime must not — it answers
            // something, anything, without dying
            None => {
                let _answered = our_answer(&name, &our_root, copy_errno);
            }
        }
    }
}
