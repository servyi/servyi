//! The comparison suite: every case runs verbatim under a real Node
//! and under this runtime's engine, and the two answers must agree
//! (`docs/design.md`, 2.6, #24).
//!
//! A case is a script in `tests/fs_conformance_cases/`, written in
//! the subset both engines share (`var`, functions, arrays with
//! `push`/`sort`/`join`, string concatenation, `try`/`catch`). It
//! receives `root`, its own scratch directory, and answers through
//! `out(line)` — one line per fact. It must print only what is the
//! same on both sides whatever the scratch directory is: codes,
//! errnos, syscalls, numbers, contents, and paths as comparisons
//! against `root` (never absolute text). Times are printed as facts
//! of them (`mtimeMs === 12345000`), never as values; directory
//! listings are sorted before printing, Node having no order to
//! promise.
//!
//! The known edges of the subset (2.6) are not printed where Node and
//! this runtime disagree by design: the errno of a synthetic error
//! (`ERR_FS_EISDIR`), the two-byte encodings, `cpSync`'s
//! dereference option. A line that differs is a divergence to fix or
//! a recorded edge to stop printing — nothing else.
//
// The script sources below are test data; they are the one class the
// inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::Engine;

/// Where the case scripts live, beside this file.
const CASES_DIR: &str = "tests/fs_conformance_cases";

/// The prologue both sides run: the scratch directory, and the one
/// channel a case answers through.
fn prologue(root: &Path, modern: bool, skips: bool, copy_errno: bool) -> String {
    format!(
        "var root = {root:?};\n\
         var results = [];\n\
         var modernNode = {modern};\n\
         var skipsNondigits = {skips};\n\
         var nodeReportsCopyErrno = {copy_errno};\n\
         function out(line) {{ results.push('' + line); }}\n"
    )
}

/// What node runs where the two engines differ by the recorded
/// subset edges (2.6): its own `fs` (ours is installed on the global),
/// and the adapters over the Buffer-shaped signatures — node reads
/// into a Buffer and writes from one; this runtime's `readSync(fd,
/// len[, position])` answers the bytes as an array and `writeSync(fd,
/// data[, position])` takes them. The cases call the adapters, never
/// the calls beneath them.
const NODE_ADAPTERS: &str = "var fs = require('fs');\n\
var modernNode = parseInt(process.versions.node) >= 20;\n\
function readSome(fd, len, pos) {\n\
  var buf = Buffer.alloc(len);\n\
  var n = pos === undefined ? fs.readSync(fd, buf, 0, len)\n\
                            : fs.readSync(fd, buf, 0, len, pos);\n\
  var bytes = [];\n\
  for (var i = 0; i < n; i++) { bytes.push(buf[i]); }\n\
  return bytes;\n\
}\n\
function writeSome(fd, data, pos) {\n\
  var buf = Buffer.from(data);\n\
  return pos === undefined ? fs.writeSync(fd, buf, 0, buf.length)\n\
                            : fs.writeSync(fd, buf, 0, buf.length, pos);\n\
}\n\
function dataOf(data) {\n\
  return Array.isArray(data) ? Buffer.from(data) : data;\n\
}\n";

/// This engine's side of the same adapters: its own calls already
/// carry the subset's shape.
const OURS_ADAPTERS: &str = "function readSome(fd, len, pos) {\n\
  return pos === undefined ? fs.readSync(fd, len) : fs.readSync(fd, len, pos);\n\
}\n\
function writeSome(fd, data, pos) {\n\
  return pos === undefined ? fs.writeSync(fd, data) : fs.writeSync(fd, data, pos);\n\
}\n\
function dataOf(data) {\n\
  return data;\n\
}\n";

/// The epilogue Node runs: its channel is the process's own output.
const NODE_EPILOGUE: &str = "console.log(results.join('\\n'));\n";

/// The epilogue this engine runs: the channel is a global read by
/// name (2.3, M12 — a string leaves the script only by name).
const OURS_EPILOGUE: &str = "globalThis.out = results.join('\\n');\n";

/// Run one case under a real Node, in its own scratch directory, and
/// answer the lines the process printed.
fn node_answer(
    case: &str,
    name: &str,
    root: &Path,
    modern: bool,
    skips: bool,
    copy_errno: bool,
) -> Vec<String> {
    let script = format!(
        "{prologue}{adapters}{case}{epilogue}",
        prologue = prologue(root, modern, skips, copy_errno),
        adapters = NODE_ADAPTERS,
        case = case,
        epilogue = NODE_EPILOGUE,
    );
    let driver = root.parent().expect("a parent").join("driver.js");
    std::fs::write(&driver, script).expect("the driver script is written");
    let run = Command::new("node")
        .arg(&driver)
        .output()
        .expect("node runs (the suite needs it on PATH)");
    assert!(
        run.status.success(),
        "node refused the case {name}:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout)
        .lines()
        .map(|line| line.to_string())
        .collect()
}

/// Run one case under this runtime's engine, in its own scratch
/// directory, and answer the lines the script left in the global
/// `out`.
fn our_answer(
    case: &str,
    root: &Path,
    modern: bool,
    skips: bool,
    copy_errno: bool,
) -> Result<Vec<String>, String> {
    let agent = root.parent().expect("a parent").join("agent");
    std::fs::create_dir_all(&agent).expect("the agent directory");
    std::fs::write(agent.join("code.ts"), "var TRANSITIONS = {};").expect("the code is written");
    let store = Arc::new(ContextStore::open(root.parent().expect("a parent")).expect("the store"));
    let engine = Engine::new(store).expect("the engine");
    let ctx = ContextId::root().new_child();
    let mut session = engine.attach(ctx).expect("the session");
    let script = format!(
        "{prologue}{adapters}{case}{epilogue}",
        prologue = prologue(root, modern, skips, copy_errno),
        adapters = OURS_ADAPTERS,
        case = case,
        epilogue = OURS_EPILOGUE,
    );
    let answered = match session.eval(&script) {
        Ok(()) => session
            .global_text("out")
            .expect("the host reads the property")
            .expect("the case answered"),
        Err(failed) => return Err(failed),
    };
    Ok(answered.lines().map(|line| line.to_string()).collect())
}

/// The case scripts, in their directory's own order.
fn cases() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(CASES_DIR);
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("the case directory") {
        let entry = entry.expect("a case entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("js") {
            let name = path
                .file_stem()
                .expect("a case name")
                .to_string_lossy()
                .into_owned();
            let body = std::fs::read_to_string(&path).expect("the case is read");
            found.push((name, body));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!found.is_empty(), "no cases in {}", dir.display());
    found
}

/// The one case that reads files of bytes finds them made here, by the
/// harness — never by the `fs` under test, so that a wrong write cannot
/// prepare the ground for a wrong read.
const SEEDED_CASE: &str = "encodings_bytes";
/// Where the harness puts them, under the case's root.
const SEEDED_DIR: &str = "seed";

/// The lengths of the files of bytes: every base64 group shape from
/// the empty file up to here, then sizes around the powers of two, and
/// one of several pages.
const EVERY_SHAPE_THROUGH: usize = 67;
const LARGER_LENGTHS: [usize; 5] = [255, 256, 257, 1000, 4096];
/// The byte values, in number.
const BYTE_VALUES: usize = 256;
/// A UTF-8 text with one-, two-, three- and four-byte characters, whose
/// bytes the `text` pattern repeats.
const TEXT: &str = "aé€𝄞日\n\"\\ z";

/// Bytes without a pattern, the same ones every time: an xorshift.
struct Scrambled(u64);

impl Scrambled {
    fn next_byte(&mut self) -> u8 {
        self.0 ^= self.0 << SHIFT_A;
        self.0 ^= self.0 >> SHIFT_B;
        self.0 ^= self.0 << SHIFT_C;
        (self.0 >> SHIFT_OUT) as u8
    }
}
const SHIFT_A: u32 = 13;
const SHIFT_B: u32 = 7;
const SHIFT_C: u32 = 17;
const SHIFT_OUT: u32 = 33;
const SCRAMBLED_START: u64 = 0x2545_f491_4f6c_dd1d;

/// Make the files of bytes the seeded case reads, under `root/seed/`:
/// for every length three patterns — the byte values in order, bytes
/// without a pattern, and the text's bytes cut where the length falls
/// (so that its last character may be an incomplete one).
fn seed(root: &Path) {
    let dir = root.join(SEEDED_DIR);
    std::fs::create_dir_all(&dir).expect("the seeded directory");
    let text = TEXT.as_bytes();
    let mut lengths: Vec<usize> = (0..=EVERY_SHAPE_THROUGH).collect();
    lengths.extend(LARGER_LENGTHS);
    for length in lengths {
        let ordered: Vec<u8> = (0..length).map(|i| (i % BYTE_VALUES) as u8).collect();
        let mut scrambled = Scrambled(SCRAMBLED_START);
        let random: Vec<u8> = (0..length).map(|_| scrambled.next_byte()).collect();
        let cut: Vec<u8> = (0..length).map(|i| text[i % text.len()]).collect();
        for (pattern, bytes) in [("cycling", ordered), ("random", random), ("text", cut)] {
            let file = dir.join(format!("{pattern}-{length}.bin"));
            std::fs::write(&file, bytes).expect("a file of bytes is written");
        }
    }
}

/// One case's two scratch directories: the sides never share state.
fn scratch(name: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let base = std::env::temp_dir();
    let one = tempfile::Builder::new()
        .prefix(&format!("conformance-{name}-node-"))
        .tempdir_in(&base)
        .expect("node's scratch");
    let two = tempfile::Builder::new()
        .prefix(&format!("conformance-{name}-ours-"))
        .tempdir_in(&base)
        .expect("the engine's scratch");
    (one, two)
}

/// How the node on this machine treats a character that is no base64
/// digit, asked of the binary itself: one write of a surrogate pair
/// between two digits — a build that stops makes nothing, one that
/// skips makes a byte. The runner's image pool mixes node builds that
/// answer differently (measured 2026-12-16), so the version cannot
/// say; the answer is injected into both engines' prologues, keeping
/// the comparison's gating symmetric.
fn node_skips_nondigits() -> bool {
    let held = tempfile::tempdir().expect("the probe's directory");
    let probe = held.path().join("lenient");
    let script = "require('fs').writeFileSync(process.argv[1], 'a\\ud83d\\ude00z', 'base64');";
    let run = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&probe)
        .output()
        .expect("node runs the probe");
    assert!(run.status.success(), "node refused the probe");
    std::fs::read(&probe).is_ok_and(|written| !written.is_empty())
}

/// Whether the node at hand reports its own copy refusals with the
/// errno, the syscall and the path: node 18.19.1's JavaScript throws
/// them so; the checks node 24 moved into C++ throw them bare (EEXIST
/// alone stayed in JavaScript and carries them). The version-stable
/// part of the family is the code — the rest compares only where the
/// node at hand says it, probed here (M36).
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

#[test]
fn every_case_answers_what_node_answers() {
    // the suite measures against the real thing: it needs node
    let node = Command::new("node")
        .arg("--version")
        .output()
        .expect("node is on PATH (the comparison suite needs it)");
    assert!(node.status.success(), "node --version failed");
    // node's own version, asked of node: the major between the `v`
    // and the first dot, read off the bytes it printed
    let printed = &node.stdout;
    let first_dot = printed.iter().position(|byte| *byte == b'.');
    let major = printed
        .get(1..first_dot.unwrap_or_default())
        .and_then(|digits| std::str::from_utf8(digits).ok())
        .and_then(|year| year.parse::<u32>().ok())
        .unwrap_or_default();
    let node_is_modern = major >= 20;
    let node_skips_nondigits = node_skips_nondigits();
    let node_reports_copy_errno = node_reports_copy_errno();

    let mut divergences = Vec::new();
    let mut skipped = Vec::new();
    for (name, case) in cases() {
        // a case may declare a node floor; below it the case is not
        // the same program node would run
        if case.contains("requires-node-20+") && !node_is_modern {
            skipped.push(name);
            continue;
        }
        let (node_dir, our_dir) = scratch(&name);
        let node_root = node_dir.path().join("root");
        let our_root = our_dir.path().join("root");
        std::fs::create_dir_all(&node_root).expect("node's scratch is made");
        std::fs::create_dir_all(&our_root).expect("the engine's scratch is made");
        if name == SEEDED_CASE {
            seed(&node_root);
            seed(&our_root);
        }

        let expected = node_answer(
            &case,
            &name,
            &node_root,
            node_is_modern,
            node_skips_nondigits,
            node_reports_copy_errno,
        );
        match our_answer(
            &case,
            &our_root,
            node_is_modern,
            node_skips_nondigits,
            node_reports_copy_errno,
        ) {
            Ok(answered) if expected == answered => {}
            Ok(answered) => divergences.push(report(&name, &expected, &answered)),
            Err(failed) => divergences.push(format!(
                "── {name}: the case itself failed under this engine: {failed}"
            )),
        }
    }
    assert!(
        divergences.is_empty(),
        "{} divergence(s) between node and this engine:\n{}",
        divergences.len(),
        divergences.join("\n")
    );
    if !skipped.is_empty() {
        println!("cases pinned to a newer node, not compared here: {skipped:?}");
    }
}

/// One divergence, shown line by line: `=` what both say, `<` node
/// only, `>` this engine only.
fn report(name: &str, expected: &[String], answered: &[String]) -> String {
    let expected: Vec<&str> = expected.iter().map(|s| s.as_str()).collect();
    let answered: Vec<&str> = answered.iter().map(|s| s.as_str()).collect();
    let mut lines = vec![format!("── {name}")];
    let mut shown = 0;
    for (place, (want, got)) in expected.iter().zip(answered.iter()).enumerate() {
        if want != got {
            lines.push(format!("  line {}: node: {want}", place + FIRST_LINE));
            lines.push(format!("  line {}: ours: {got}", place + FIRST_LINE));
            shown += 1;
        }
    }
    for (place, want) in expected.iter().enumerate().skip(answered.len()) {
        lines.push(format!("  line {}: node only: {want}", place + FIRST_LINE));
        shown += 1;
    }
    for (place, got) in answered.iter().enumerate().skip(expected.len()) {
        lines.push(format!("  line {}: ours only: {got}", place + FIRST_LINE));
        shown += 1;
    }
    if shown == 0 {
        // same lines, different separation: show both whole
        lines.push(format!("  node:  {expected:?}"));
        lines.push(format!("  ours:  {answered:?}"));
    }
    lines.join("\n")
}

/// The first line's number, as a report shows it.
const FIRST_LINE: usize = 1;
