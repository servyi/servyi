//! The Node `fs` surface the script sees (`docs/design.md`, 2.6): the
//! functions, the `Stats`/`Dirent` shapes, the constants, and the error
//! objects a failed call throws.
//
// The script sources, expected texts and small numbers below are test
// data; they are the one class the inline_literal policy exempts via
// allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::path::Path;
use std::sync::Arc;

use servyi_runtime::context::ContextStore;
use servyi_runtime::context_id::ContextId;
use servyi_runtime::engine::{Engine, Session};

/// What a script answers when a check holds.
const YES: i64 = 1;
/// The first byte of `'hello'`, as a script check's expected element.
const HELLO_FIRST: i64 = 104;
/// The length of `'hello'` in bytes.
const HELLO_LEN: i64 = 5;

/// The agent's loaded code: one transition, so the engine-subset test
/// can tell the fs surface joined the globals without displacing any.
const CODE: &str = "var TRANSITIONS = { use: function (s) { return s; } };";

fn engine_on(dir: &Path) -> Engine {
    let agent = dir.join("agent");
    std::fs::create_dir_all(&agent).expect("the agent directory");
    std::fs::write(agent.join("code.ts"), CODE).expect("the code is written");
    let store = ContextStore::open(dir).expect("the store opens");
    Engine::new(Arc::new(store)).expect("the engine starts")
}

/// A thread joined under a fresh context id.
fn join(engine: &Engine) -> Session {
    let ctx = ContextId::root().new_child();
    engine.attach(ctx).expect("the thread joins")
}

/// A session with the temporary directory bound to the script-side
/// `root`: the scripts address it by absolute path, Node semantics
/// (#24 — no jail, `/` is the container's).
fn rooted(dir: &Path, engine: &Engine) -> Session {
    let mut session = join(engine);
    let root = dir.path_string();
    session
        .eval(&format!("var root = {root:?};"))
        .expect("the root binds");
    session
}

/// The text an expression leaves in the global `out`: a string leaves
/// the script only by name (2.3).
fn text(session: &mut Session, expression: &str) -> String {
    session
        .eval(&format!("globalThis.out = {expression}; 1"))
        .expect("the script runs");
    session
        .global_text("out")
        .expect("the host reads the property")
        .expect("a string")
}

/// The answer of a check the script evaluates: 1 when it holds.
fn answer(session: &mut Session, check: &str) -> i64 {
    session
        .eval_number(&format!("({check}) ? 1 : 0"))
        .expect("the script runs")
        .expect("the check answers a small integer")
}

/// A script that must hold, with the failure shown.
fn holds(session: &mut Session, check: &str) {
    assert_eq!(answer(session, check), YES, "the script disagrees: {check}");
}

/// Run a script that may throw, and report what the script caught:
/// the error's `code`, `errno`, `syscall` and `path` joined, or
/// `no-throw` when nothing threw.
fn caught(session: &mut Session, action: &str) -> String {
    session
        .eval(&format!(
            "try {{ {action}; globalThis.out = 'no-throw'; }} \
             catch (e) {{ globalThis.out = e.code + '|' + e.errno + '|' \
             + e.syscall + '|' + e.path; }}"
        ))
        .expect("the script runs");
    session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the catch report")
}

/// The path trait this file needs: every script address is absolute.
trait PathString {
    fn path_string(&self) -> String;
}

impl PathString for Path {
    fn path_string(&self) -> String {
        self.to_str().expect("a utf-8 path").to_string()
    }
}

impl PathString for tempfile::TempDir {
    fn path_string(&self) -> String {
        self.path().path_string()
    }
}

#[test]
fn the_fs_global_carries_the_functions_and_constants() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    holds(&mut session, "typeof fs === 'object'");
    // the read/write core
    holds(&mut session, "typeof fs.readFileSync === 'function'");
    holds(&mut session, "typeof fs.writeFileSync === 'function'");
    holds(&mut session, "typeof fs.openSync === 'function'");
    // the constructors are functions too, as in Node
    holds(&mut session, "typeof fs.Stats === 'function'");
    holds(&mut session, "typeof fs.Dirent === 'function'");
    // the constants carry Linux's values
    holds(&mut session, "fs.constants.O_CREAT === 64");
    holds(&mut session, "fs.constants.O_TRUNC === 512");
    holds(&mut session, "fs.constants.F_OK === 0");
    holds(&mut session, "fs.constants.UV_FS_O_RDONLY === 0");

    // the engine's own tools stay out of the script's reach (#25), and
    // the context API's globals are still in place: fs joins them
    // without displacing anything
    holds(&mut session, "typeof KetteTools === 'undefined'");
    holds(&mut session, "typeof record === 'function'");
    holds(&mut session, "typeof get_current_context === 'function'");
    holds(&mut session, "typeof get_content === 'function'");
}

#[test]
fn a_write_then_read_round_trips_text_and_bytes() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/a.txt', 'hello');")
        .expect("the write runs");
    // the encoding reads the text back
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/a.txt', 'utf8')"),
        "hello"
    );
    // the options object carries the encoding too
    assert_eq!(
        text(
            &mut session,
            "fs.readFileSync(root + '/a.txt', {encoding: 'utf8'})"
        ),
        "hello"
    );
    // without an encoding the read answers the byte array
    holds(
        &mut session,
        "fs.readFileSync(root + '/a.txt').length === 5",
    );
    holds(
        &mut session,
        &format!("fs.readFileSync(root + '/a.txt')[0] === {HELLO_FIRST}"),
    );
    // the host sees the same bytes the script wrote
    let host_bytes = std::fs::read(dir.path().join("a.txt")).expect("the host reads it back");
    assert_eq!(host_bytes, b"hello");
}

#[test]
fn a_byte_array_write_round_trips() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/b.bin', [104, 101, 108, 108, 111]);")
        .expect("the byte write runs");
    let host_bytes = std::fs::read(dir.path().join("b.bin")).expect("the host reads it back");
    assert_eq!(host_bytes, b"hello");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/b.bin', 'utf8')"),
        "hello"
    );
}

#[test]
fn appending_grows_the_file() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/grow.txt', 'one'); \
             fs.appendFileSync(root + '/grow.txt', 'two');",
        )
        .expect("the appends run");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/grow.txt', 'utf8')"),
        "onetwo"
    );
}

#[test]
fn truncating_shortens_the_file() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/long.txt', 'truncate-me'); \
             fs.truncateSync(root + '/long.txt', 8);",
        )
        .expect("the truncate runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/long.txt', 'utf8')"),
        "truncate"
    );
}

#[test]
fn exists_answers_for_files_and_directories_and_nothing() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/here.txt', 'x'); fs.mkdirSync(root + '/d');")
        .expect("the setup runs");
    holds(&mut session, "fs.existsSync(root + '/here.txt') === true");
    holds(&mut session, "fs.existsSync(root + '/d') === true");
    holds(&mut session, "fs.existsSync(root + '/gone') === false");
    holds(&mut session, "fs.existsSync(root + '/d/inner') === false");
}

#[test]
fn stat_reports_the_size_and_the_type_tests() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/s.txt', 'hello'); fs.mkdirSync(root + '/sd');")
        .expect("the setup runs");
    holds(
        &mut session,
        &format!("fs.statSync(root + '/s.txt').size === {HELLO_LEN}"),
    );
    holds(
        &mut session,
        "fs.statSync(root + '/s.txt').isFile() === true",
    );
    holds(
        &mut session,
        "fs.statSync(root + '/s.txt').isDirectory() === false",
    );
    holds(
        &mut session,
        "fs.statSync(root + '/sd').isDirectory() === true",
    );
    holds(&mut session, "fs.statSync(root + '/sd').isFile() === false");
    // the times are whole milliseconds since the epoch
    holds(
        &mut session,
        "typeof fs.statSync(root + '/s.txt').mtimeMs === 'number'",
    );
    holds(&mut session, "fs.statSync(root + '/s.txt').mtimeMs > 0");
}

#[test]
fn a_missing_path_throws_the_node_shaped_error() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.readFileSync(root + '/nope.txt')");
    assert_eq!(
        report,
        format!("ENOENT|-2|open|{}/nope.txt", dir.path_string())
    );
    // the error carries its message too
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync('nope.txt'); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("ENOENT") && message.contains("nope.txt"),
        "the message names the error and the path: {message}"
    );
}

#[test]
fn mkdir_over_an_existing_directory_fails_closed() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.mkdirSync(root + '/d');")
        .expect("the first mkdir runs");
    let report = caught(&mut session, "fs.mkdirSync(root + '/d')");
    assert_eq!(report, format!("EEXIST|-17|mkdir|{}/d", dir.path_string()));
}

#[test]
fn readdir_lists_the_names_and_the_types() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/walk'); \
             fs.writeFileSync(root + '/walk/one.txt', '1'); \
             fs.writeFileSync(root + '/walk/two.txt', '2'); \
             fs.mkdirSync(root + '/walk/sub');",
        )
        .expect("the setup runs");
    // the plain read lists the names
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk').indexOf('one.txt') >= 0",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk').indexOf('two.txt') >= 0",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk').indexOf('sub') >= 0",
    );
    holds(&mut session, "fs.readdirSync(root + '/walk').length === 3");
    // withFileTypes answers Dirents: the names and the type tests
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk', {withFileTypes: true})[0].name === 'one.txt'",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk', {withFileTypes: true})[0].isFile() === true",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/walk', {withFileTypes: true}).length === 3",
    );
}

#[test]
fn with_file_types_tells_directories_from_files() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/types'); \
             fs.writeFileSync(root + '/types/f', 'x'); \
             fs.mkdirSync(root + '/types/dd');",
        )
        .expect("the setup runs");
    session
        .eval(
            "var entries = fs.readdirSync(root + '/types', {withFileTypes: true}); \
             var names = ''; \
             for (var i = 0; i < entries.length; i++) { \
               if (entries[i].isDirectory()) { names = names + entries[i].name; } \
             } \
             globalThis.out = names;",
        )
        .expect("the loop runs");
    let only_dir = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the directory's name");
    assert_eq!(only_dir, "dd");
}

#[test]
fn rm_removes_files_and_recursively_removes_trees() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/tree'); \
             fs.writeFileSync(root + '/tree/leaf.txt', 'x'); \
             fs.mkdirSync(root + '/tree/inner'); \
             fs.writeFileSync(root + '/tree/inner/deep.txt', 'x');",
        )
        .expect("the setup runs");
    // a file goes with a plain rm
    session
        .eval("fs.rmSync(root + '/tree/leaf.txt');")
        .expect("the file rm runs");
    holds(
        &mut session,
        "fs.existsSync(root + '/tree/leaf.txt') === false",
    );
    // the tree goes with recursive
    session
        .eval("fs.rmSync(root + '/tree', {recursive: true});")
        .expect("the tree rm runs");
    holds(&mut session, "fs.existsSync(root + '/tree') === false");
}

#[test]
fn rm_of_a_full_tree_without_recursive_fails_closed() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/full'); \
             fs.writeFileSync(root + '/full/keep.txt', 'x');",
        )
        .expect("the setup runs");
    let report = caught(&mut session, "fs.rmSync(root + '/full')");
    assert_eq!(
        report,
        format!("ENOTEMPTY|-39|rm|{}/full", dir.path_string())
    );
    // the tree survives
    holds(
        &mut session,
        "fs.existsSync(root + '/full/keep.txt') === true",
    );
}

#[test]
fn links_readlink_and_realpath_agree() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/target.txt', 'x'); \
             fs.symlinkSync(root + '/target.txt', root + '/alias');",
        )
        .expect("the setup runs");
    // the link points where it was made to point
    assert_eq!(
        text(&mut session, "fs.readlinkSync(root + '/alias')"),
        format!("{}/target.txt", dir.path_string())
    );
    // realpath resolves the link to the file's own path
    assert_eq!(
        text(&mut session, "fs.realpathSync(root + '/alias')"),
        format!("{}/target.txt", dir.path_string())
    );
    // lstat sees the link itself, stat sees through it
    holds(
        &mut session,
        "fs.lstatSync(root + '/alias').isSymbolicLink() === true",
    );
    holds(
        &mut session,
        "fs.statSync(root + '/alias').isFile() === true",
    );
    holds(
        &mut session,
        "fs.lstatSync(root + '/alias').isFile() === false",
    );
}

#[test]
fn copy_file_and_cp_copy_directories() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/orig.txt', 'copy me'); \
             fs.copyFileSync(root + '/orig.txt', root + '/copy.txt');",
        )
        .expect("the file copy runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/copy.txt', 'utf8')"),
        "copy me"
    );

    session
        .eval(
            "fs.mkdirSync(root + '/src'); \
             fs.writeFileSync(root + '/src/one.txt', '1'); \
             fs.mkdirSync(root + '/src/nest'); \
             fs.writeFileSync(root + '/src/nest/two.txt', '2'); \
             fs.cpSync(root + '/src', root + '/dst', {recursive: true});",
        )
        .expect("the directory copy runs");
    assert_eq!(
        text(
            &mut session,
            "fs.readFileSync(root + '/dst/one.txt', 'utf8')"
        ),
        "1"
    );
    assert_eq!(
        text(
            &mut session,
            "fs.readFileSync(root + '/dst/nest/two.txt', 'utf8')"
        ),
        "2"
    );
}

#[test]
fn descriptors_open_write_read_and_close() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // write over a descriptor
    session
        .eval(
            "var fd = fs.openSync(root + '/d.txt', 'w'); \
             fs.writeSync(fd, 'written'); \
             fs.closeSync(fd);",
        )
        .expect("the descriptor write runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/d.txt', 'utf8')"),
        "written"
    );
    // fstat over a descriptor answers the Stats shape
    holds(
        &mut session,
        "fs.fstatSync(fs.openSync(root + '/d.txt', 'r')).isFile() === true",
    );
}

#[test]
fn a_used_descriptor_cannot_be_reused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "var fd = fs.openSync(root + '/closed.txt', 'w'); \
             fs.writeSync(fd, 'x'); fs.closeSync(fd);",
        )
        .expect("the setup runs");
    let report = caught(&mut session, "fs.writeSync(fd, 'y')");
    assert_eq!(report, "EBADF|-9|write|3");
}

#[test]
fn mkdtemp_makes_a_unique_suffixed_directory() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the name carries the prefix, and two asks make two directories
    let one = text(&mut session, "fs.mkdtempSync(root + '/pre-')");
    let two = text(&mut session, "fs.mkdtempSync(root + '/pre-')");
    assert_ne!(one, two, "two mkdtemp asks must not make one directory");
    assert!(
        one.contains("pre-") && two.contains("pre-"),
        "the names are {one}, {two}"
    );
    holds(&mut session, &format!("fs.existsSync('{one}') === true"));
    holds(&mut session, &format!("fs.existsSync('{two}') === true"));
}

#[test]
fn chmod_changes_the_mode_stat_reports() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/mode.txt', 'x'); \
             fs.chmodSync(root + '/mode.txt', 0o600);",
        )
        .expect("the chmod runs");
    holds(
        &mut session,
        "(fs.statSync(root + '/mode.txt').mode & 0o777) === 0o600",
    );
}

#[test]
fn a_wrongly_shaped_call_fails_with_a_type_report() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a not-a-string path is Node's type error: the code names the
    // argument, not a syscall failure
    session
        .eval(
            "try { fs.readFileSync(42); } \
             catch (e) { globalThis.out = e.code + '|' + e.errno + '|' + e.syscall; } 1",
        )
        .expect("the script runs");
    let report = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the type report");
    assert_eq!(report, "ERR_INVALID_ARG_TYPE|undefined|open");
    // the message names the argument, as Node's does
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(42); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("path") && message.contains("type string"),
        "the message names the argument and its type: {message}"
    );
}
