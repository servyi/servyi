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
    holds(&mut session, "typeof fs.renameSync === 'function'");
    holds(&mut session, "typeof fs.readSync === 'function'");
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
fn an_empty_path_is_a_path_on_the_error() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // Node 24's answer: the empty path is on the error, and quoted in
    // the message — not taken for "no path" (node 18 left it off; M25)
    let report = caught(&mut session, "fs.readFileSync('')");
    assert_eq!(report, "ENOENT|-2|open|");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(''); } catch (e) { return e.message; } })()",
    );
    assert_eq!(message, "ENOENT: no such file or directory, open ''");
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
fn rm_of_a_full_tree_without_recursive_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/full'); \
             fs.writeFileSync(root + '/full/keep.txt', 'x');",
        )
        .expect("the setup runs");
    // Node's own refusal, its own code (an earlier round had ENOTEMPTY
    // here, which is rmdirSync's refusal, not rm's; the comparison
    // suite measured it straight) — and the one error whose errno Node
    // gives as it is, un-negated: 21
    let report = caught(&mut session, "fs.rmSync(root + '/full')");
    assert_eq!(
        report,
        format!("ERR_FS_EISDIR|21|rm|{}/full", dir.path_string())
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
    // Node leaves `path` off a descriptor error: the message carries
    // the fd, the object does not
    let report = caught(&mut session, "fs.writeSync(fd, 'y')");
    assert_eq!(report, "EBADF|-9|write|undefined");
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
    // argument, not a syscall failure. A number is no type error: it
    // stands for an open file, and a number that is none is the
    // failure of the call Node makes of it first
    session
        .eval(
            "try { fs.readFileSync(true); } \
             catch (e) { globalThis.out = e.code + '|' + e.errno + '|' + e.syscall; } 1",
        )
        .expect("the script runs");
    let report = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the type report");
    assert_eq!(report, "ERR_INVALID_ARG_TYPE|undefined|undefined");
    assert_eq!(
        caught(&mut session, "fs.readFileSync(42)"),
        "EBADF|-9|fstat|undefined"
    );
    // the message names the argument, as Node's does
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(true); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("path") && message.contains("type string"),
        "the message names the argument and its type: {message}"
    );
}

#[test]
fn rename_moves_a_file_and_names_both_paths() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/before.txt', 'moved'); \
             fs.renameSync(root + '/before.txt', root + '/after.txt');",
        )
        .expect("the rename runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/after.txt', 'utf8')"),
        "moved"
    );
    holds(
        &mut session,
        "fs.existsSync(root + '/before.txt') === false",
    );

    // the error carries both paths, Node's shape
    let report = caught(
        &mut session,
        "fs.renameSync(root + '/no-a.txt', root + '/no-b.txt')",
    );
    assert_eq!(
        report,
        format!("ENOENT|-2|rename|{}/no-a.txt", dir.path_string())
    );
    // and the dest property rides along
    let dest = text(
        &mut session,
        "'' + (function () { try { fs.renameSync('/no-a', '/no-b'); } catch (e) { return e.dest; } })()",
    );
    assert_eq!(dest, "/no-b");
}

#[test]
fn read_sync_round_trips_over_a_descriptor() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the subset's shape: readSync(fd, len[, position]) answers the
    // bytes as an array — the engine has no Buffer to read into (2.6)
    session
        .eval(
            "fs.writeFileSync(root + '/d.bin', 'abcdef'); \
             var fd = fs.openSync(root + '/d.bin', 'r'); \
             globalThis.out = ''; \
             var one = fs.readSync(fd, 4); \
             for (var i = 0; i < one.length; i++) { globalThis.out = globalThis.out + one[i] + ' '; } \
             var two = fs.readSync(fd, 2, 1); \
             globalThis.out = globalThis.out + two[0] + ' ' + two[1]; \
             fs.closeSync(fd);",
        )
        .expect("the reads run");
    let read = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the bytes");
    // from the start: a b c d; from position 1: b c
    assert_eq!(read, "97 98 99 100 98 99");

    // the end of the file answers an empty array, a closed descriptor
    // names the read
    session
        .eval(
            "fd = fs.openSync(root + '/d.bin', 'r'); \
             globalThis.out = 'len ' + fs.readSync(fd, 100).length; \
             fs.closeSync(fd);",
        )
        .expect("the long read runs");
    let at_end = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the length");
    assert_eq!(at_end, "len 6");
    let report = caught(&mut session, "fs.readSync(fd, 4)");
    assert_eq!(report, "EBADF|-9|read|undefined");
}

#[test]
fn access_answers_what_the_kernel_allows() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/seen.txt', 'x');")
        .expect("the setup runs");
    holds(
        &mut session,
        "fs.accessSync(root + '/seen.txt') === undefined",
    );
    let report = caught(&mut session, "fs.accessSync(root + '/absent.txt')");
    assert_eq!(
        report,
        format!("ENOENT|-2|access|{}/absent.txt", dir.path_string())
    );
}

#[test]
fn hard_links_share_the_file() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/origin.txt', 'shared'); \
             fs.linkSync(root + '/origin.txt', root + '/second.txt');",
        )
        .expect("the link runs");
    assert_eq!(
        text(
            &mut session,
            "fs.readFileSync(root + '/second.txt', 'utf8')"
        ),
        "shared"
    );
    // two names, one inode
    holds(
        &mut session,
        "fs.statSync(root + '/second.txt').nlink === 2",
    );
}

#[test]
fn chown_answers_for_the_owners_own_ids() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the file's own ids are the ones every user may set: a change to
    // another owner needs privileges the test cannot assume
    session
        .eval(
            "fs.writeFileSync(root + '/owned.txt', 'x'); \
             fs.writeFileSync(root + '/linked.txt', 'y'); \
             fs.symlinkSync(root + '/owned.txt', root + '/alias'); \
             var me = fs.statSync(root + '/owned.txt'); \
             globalThis.out = '' + fs.chownSync(root + '/owned.txt', me.uid, me.gid) \
               + ' ' + fs.lchownSync(root + '/alias', me.uid, me.gid); \
             var fd = fs.openSync(root + '/linked.txt', 'r'); \
             fs.fchownSync(fd, me.uid, me.gid); fs.closeSync(fd);",
        )
        .expect("the chowns run");
    let answer = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the answer");
    assert_eq!(answer, "undefined undefined");
    // the stats still answer, and the link is still a link
    holds(&mut session, "fs.statSync(root + '/owned.txt').size === 1");
    holds(&mut session, "fs.statSync(root + '/owned.txt').mtimeMs > 0");
    holds(
        &mut session,
        "fs.lstatSync(root + '/alias').isSymbolicLink() === true",
    );
}

#[test]
fn chown_refuses_ids_out_of_the_kernel_range() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/ids.txt', 'x');")
        .expect("the setup runs");
    // Node's range: >= -1 (the kernel's own "change nothing") and
    // <= 4294967295
    let report = caught(&mut session, "fs.chownSync(root + '/ids.txt', -5, 0)");
    assert_eq!(report, "ERR_OUT_OF_RANGE|undefined|undefined|undefined");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.chownSync(root + '/ids.txt', -5, 0); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("uid") && message.contains("out of range"),
        "the message names the argument and the fault: {message}"
    );
    // -1 is the kernel's own "change nothing", not a range fault
    holds(
        &mut session,
        "fs.chownSync(root + '/ids.txt', -1, -1) === undefined",
    );
}

#[test]
fn utimes_set_the_times_stat_reports() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/timed.txt', 'x'); \
             fs.utimesSync(root + '/timed.txt', 12345, 54321);",
        )
        .expect("the utimes runs");
    holds(
        &mut session,
        "fs.statSync(root + '/timed.txt').atimeMs === 12345000",
    );
    holds(
        &mut session,
        "fs.statSync(root + '/timed.txt').mtimeMs === 54321000",
    );

    // the link's own times, over a descriptor
    session
        .eval(
            "fs.symlinkSync(root + '/timed.txt', root + '/when'); \
             fs.lutimesSync(root + '/when', 111, 111); \
             var fd = fs.openSync(root + '/timed.txt', 'r'); \
             fs.futimesSync(fd, 222, 222); fs.closeSync(fd);",
        )
        .expect("the link and descriptor times run");
    holds(
        &mut session,
        "fs.lstatSync(root + '/when').mtimeMs === 111000",
    );
    holds(
        &mut session,
        "fs.statSync(root + '/timed.txt').atimeMs === 222000",
    );
}

#[test]
fn statfs_reports_the_file_system() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    holds(&mut session, "fs.statfsSync(root).bsize > 0");
    holds(&mut session, "fs.statfsSync(root).blocks > 0");
    holds(&mut session, "typeof fs.statfsSync(root).type === 'number'");
    // the errno shape for a missing path
    let report = caught(&mut session, "fs.statfsSync(root + '/absent')");
    assert_eq!(
        report,
        format!("ENOENT|-2|statfs|{}/absent", dir.path_string())
    );
}

#[test]
fn fchmod_changes_the_mode_over_the_descriptor() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "var fd = fs.openSync(root + '/f.txt', 'w'); \
             fs.fchmodSync(fd, 0o640); fs.closeSync(fd);",
        )
        .expect("the fchmod runs");
    holds(
        &mut session,
        "(fs.statSync(root + '/f.txt').mode & 0o777) === 0o640",
    );
}

#[test]
fn the_sync_calls_answer_and_name_their_descriptor() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/synced.txt', 'x'); \
             var fd = fs.openSync(root + '/synced.txt', 'r+'); \
             globalThis.out = '' + fs.fsyncSync(fd) + ' ' + fs.fdatasyncSync(fd) + ' ' + (fs.ftruncateSync(fd, 1) === undefined); \
             fs.closeSync(fd);",
        )
        .expect("the syncs run");
    let answer = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the answer");
    assert_eq!(answer, "undefined undefined true");
    holds(&mut session, "fs.statSync(root + '/synced.txt').size === 1");
    // a closed descriptor names its own syscall
    let report = caught(&mut session, "fs.fdatasyncSync(fd)");
    assert_eq!(report, "EBADF|-9|fdatasync|undefined");
}

#[test]
fn unlink_and_rmdir_remove_their_own_paths() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/gone.txt', 'x'); \
             fs.mkdirSync(root + '/gone-dir'); \
             fs.unlinkSync(root + '/gone.txt'); \
             fs.rmdirSync(root + '/gone-dir');",
        )
        .expect("the removals run");
    // the paths answer their own errors afterwards
    let file_report = caught(&mut session, "fs.readFileSync(root + '/gone.txt')");
    assert_eq!(
        file_report,
        format!("ENOENT|-2|open|{}/gone.txt", dir.path_string())
    );
    let dir_report = caught(&mut session, "fs.readdirSync(root + '/gone-dir')");
    assert_eq!(
        dir_report,
        format!("ENOENT|-2|scandir|{}/gone-dir", dir.path_string())
    );
}

#[test]
fn recursive_readdir_lists_the_joined_paths() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/top/inner', {recursive: true}); \
             fs.writeFileSync(root + '/top/one.txt', '1'); \
             fs.writeFileSync(root + '/top/inner/deep.txt', '2');",
        )
        .expect("the tree is made");
    // the plain recursive read lists the joined paths, Node's shape
    holds(
        &mut session,
        "fs.readdirSync(root + '/top', {recursive: true}).length === 3",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/top', {recursive: true}).indexOf('one.txt') >= 0",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/top', {recursive: true}).indexOf('inner/deep.txt') >= 0",
    );
    // the Dirents carry the basename and the parent (Node's `path`)
    holds(
        &mut session,
        "fs.readdirSync(root + '/top', {recursive: true, withFileTypes: true})[1].name === 'inner'",
    );
    holds(
        &mut session,
        "fs.readdirSync(root + '/top', {recursive: true, withFileTypes: true})[1].path === root + '/top'",
    );
}

#[test]
fn open_reads_the_flag_letters_and_the_bits() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // 'a' writes at the end
    session
        .eval(
            "fs.writeFileSync(root + '/flags.txt', 'one'); \
             var fd = fs.openSync(root + '/flags.txt', 'a'); \
             fs.writeSync(fd, 'two'); fs.closeSync(fd);",
        )
        .expect("the append runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/flags.txt', 'utf8')"),
        "onetwo"
    );

    // 'wx' refuses an existing path
    let report = caught(&mut session, "fs.openSync(root + '/flags.txt', 'wx')");
    assert_eq!(
        report,
        format!("EEXIST|-17|open|{}/flags.txt", dir.path_string())
    );

    // the numeric bits create and truncate
    session
        .eval(
            "fs.writeFileSync(root + '/bits.txt', 'to be replaced'); \
             fd = fs.openSync(root + '/bits.txt', fs.constants.O_WRONLY | fs.constants.O_TRUNC); \
             fs.writeSync(fd, 'bits'); fs.closeSync(fd);",
        )
        .expect("the bits run");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/bits.txt', 'utf8')"),
        "bits"
    );
}

#[test]
fn write_sync_position_writes_where_asked() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/pos.txt', '0123456789'); \
             var fd = fs.openSync(root + '/pos.txt', 'r+'); \
             fs.writeSync(fd, 'AB', 2); fs.closeSync(fd);",
        )
        .expect("the positioned write runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/pos.txt', 'utf8')"),
        "01AB456789"
    );
}

#[test]
fn mkdir_recursive_answers_the_first_level_it_made() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a fresh chain answers the first level it created, Node's own
    // answer; an all-existing chain answers undefined
    assert_eq!(
        text(
            &mut session,
            "fs.mkdirSync(root + '/chain/a/b', {recursive: true})"
        ),
        format!("{}/chain", dir.path_string())
    );
    holds(
        &mut session,
        "fs.mkdirSync(root + '/chain/a/b', {recursive: true}) === undefined",
    );
}

#[test]
fn open_creates_with_the_mode_given() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "var fd = fs.openSync(root + '/mode.txt', 'w', 0o600); \
             fs.closeSync(fd);",
        )
        .expect("the mode open runs");
    holds(
        &mut session,
        "(fs.statSync(root + '/mode.txt').mode & 0o777) === 0o600",
    );
}

#[test]
fn a_freed_descriptor_is_lent_out_again() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let let_engine = engine;
    let mut session = rooted(dir.path(), &let_engine);

    session
        .eval(
            "fs.writeFileSync(root + '/again.txt', 'recycled'); \
             var first = fs.openSync(root + '/again.txt', 'r'); \
             fs.closeSync(first); \
             var second = fs.openSync(root + '/again.txt', 'r'); \
             globalThis.out = '' + second + ' ' + fs.readSync(second, 9).length; \
             fs.closeSync(second);",
        )
        .expect("the recycling runs");
    let answer = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the answer");
    assert_eq!(answer, "3 8");
}

#[test]
fn readdir_of_a_file_answers_enotdir() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/afile.txt', 'x');")
        .expect("the setup runs");
    let report = caught(&mut session, "fs.readdirSync(root + '/afile.txt')");
    assert_eq!(
        report,
        format!("ENOTDIR|-20|scandir|{}/afile.txt", dir.path_string())
    );
}

#[test]
fn read_of_a_directory_names_the_read() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.mkdirSync(root + '/adir');")
        .expect("the setup runs");
    // the errno is the read's own, and so is the syscall
    let report = caught(&mut session, "fs.readFileSync(root + '/adir')");
    assert_eq!(report, "EISDIR|-21|read|undefined");
}

#[test]
fn truncate_of_a_missing_file_names_the_open() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.truncateSync(root + '/absent.txt', 3)");
    assert_eq!(
        report,
        format!("ENOENT|-2|open|{}/absent.txt", dir.path_string())
    );
}

#[test]
fn a_bad_encoding_value_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/text.txt', 'x');")
        .expect("the setup runs");
    let report = caught(
        &mut session,
        "fs.readFileSync(root + '/text.txt', {encoding: 42})",
    );
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    // Node's own, famously inverted, wording
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(root + '/text.txt', {encoding: 42}); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("invalid encoding"),
        "the message says what is invalid: {message}"
    );
}

#[test]
fn a_null_byte_in_a_path_is_refused_at_the_door() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.readFileSync('/tmp/a\\0b.txt')");
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync('/tmp/a\\0b.txt'); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("null bytes"),
        "the message names the fault: {message}"
    );
}

#[test]
fn the_encodings_answer_node_decodings() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // 35 f7 ff 00 41: the bytes every decoding below is measured on
    session
        .eval("fs.writeFileSync(root + '/b.bin', [0x35, 0xf7, 0xff, 0x00, 0x41]);")
        .expect("the bytes are written");
    let read = |session: &mut Session, encoding: &str| {
        text(
            session,
            &format!("fs.readFileSync(root + '/b.bin', {encoding:?})"),
        )
    };
    // utf8, its spellings, and the lossy replacement of bad bytes
    assert_eq!(read(&mut session, "utf8"), "5\u{fffd}\u{fffd}\u{0}A");
    assert_eq!(read(&mut session, "UTF8"), "5\u{fffd}\u{fffd}\u{0}A");
    assert_eq!(read(&mut session, "utf-8"), "5\u{fffd}\u{fffd}\u{0}A");
    // latin1 and its binary spelling: a byte a character
    assert_eq!(read(&mut session, "latin1"), "5\u{f7}\u{ff}\u{0}A");
    assert_eq!(read(&mut session, "binary"), "5\u{f7}\u{ff}\u{0}A");
    // ascii: the high bit dropped
    assert_eq!(read(&mut session, "ascii"), "5w\u{7f}\u{0}A");
    // hex: lowercase, two digits a byte; base64: padded
    assert_eq!(read(&mut session, "hex"), "35f7ff0041");
    assert_eq!(read(&mut session, "HEX"), "35f7ff0041");
    assert_eq!(read(&mut session, "base64"), "Nff/AEE=");
    // an empty encoding is no encoding (Node answers the bytes); an
    // object carries the encoding as its property
    holds(
        &mut session,
        "fs.readFileSync(root + '/b.bin', {encoding: ''}).length === 5",
    );
    // with no encoding at all: the byte array
    holds(
        &mut session,
        "fs.readFileSync(root + '/b.bin').length === 5",
    );
    holds(
        &mut session,
        "fs.readFileSync(root + '/b.bin', {encoding: 'hex'}) === '35f7ff0041'",
    );
}

#[test]
fn an_unknown_encoding_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/t.txt', 'x');")
        .expect("the setup runs");
    let report = caught(&mut session, "fs.readFileSync(root + '/t.txt', 'bogus')");
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(root + '/t.txt', 'bogus'); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("Received 'bogus'"),
        "the message names the value: {message}"
    );
}

#[test]
fn writes_read_the_flag_and_mode_options() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the flag `r+` writes in place, not over
    session
        .eval(
            "fs.writeFileSync(root + '/wf.txt', 'one'); \
             fs.writeFileSync(root + '/wf.txt', 'XX', {flag: 'r+'});",
        )
        .expect("the flagged write runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/wf.txt', 'utf8')"),
        "XXe"
    );
    // the mode a create makes the file with
    session
        .eval(
            "fs.writeFileSync(root + '/wm.txt', 'x', {mode: 0o640}); \
             fs.appendFileSync(root + '/wa.txt', 'a', {mode: 0o600}); \
             fs.writeFileSync(root + '/wo.txt', 'x');",
        )
        .expect("the mode writes run");
    holds(
        &mut session,
        "(fs.statSync(root + '/wm.txt').mode & 0o777) === 0o640",
    );
    holds(
        &mut session,
        "(fs.statSync(root + '/wa.txt').mode & 0o777) === 0o600",
    );
    // without a mode, the create keeps the default the kernel's umask
    // leaves of 0o666 — asserted relative to a plain openSync's answer
    session
        .eval("var fd = fs.openSync(root + '/plain.txt', 'w'); fs.closeSync(fd);")
        .expect("the plain create runs");
    holds(
        &mut session,
        "(fs.statSync(root + '/wo.txt').mode & 0o777) === (fs.statSync(root + '/plain.txt').mode & 0o777)",
    );
    // a write's flag answers its own error
    let report = caught(
        &mut session,
        "fs.writeFileSync(root + '/wf.txt', 'x', {flag: 'wx'})",
    );
    assert_eq!(
        report,
        format!("EEXIST|-17|open|{}/wf.txt", dir.path_string())
    );
}

#[test]
fn mkdir_honors_the_mode_option() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.mkdirSync(root + '/md', {mode: 0o750});")
        .expect("the mode mkdir runs");
    holds(
        &mut session,
        "(fs.statSync(root + '/md').mode & 0o777) === 0o750",
    );
}

#[test]
fn cp_copies_links_as_links_and_directory_modes() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/sm'); \
             fs.writeFileSync(root + '/sm/f', 'x'); \
             fs.symlinkSync(root + '/sm/f', root + '/sm/when'); \
             fs.chmodSync(root + '/sm', 0o700); \
             fs.cpSync(root + '/sm', root + '/sm-copy', {recursive: true});",
        )
        .expect("the tree copy runs");
    // the link was copied as the link itself, Node's default
    holds(
        &mut session,
        "fs.lstatSync(root + '/sm-copy/when').isSymbolicLink() === true",
    );
    holds(
        &mut session,
        "fs.readFileSync(root + '/sm-copy/when', 'utf8') === 'x'",
    );
    // the directory's mode rode along; the file kept its own
    holds(
        &mut session,
        "(fs.statSync(root + '/sm-copy').mode & 0o777) === 0o700",
    );
    holds(
        &mut session,
        "(fs.statSync(root + '/sm-copy/f').mode & 0o777) === (fs.statSync(root + '/sm/f').mode & 0o777)",
    );
    // a single link copies as a link too, without the tree
    session
        .eval("fs.cpSync(root + '/sm/when', root + '/one-link');")
        .expect("the link copy runs");
    holds(
        &mut session,
        "fs.lstatSync(root + '/one-link').isSymbolicLink() === true",
    );
    // a directory without recursive is Node's own refusal, now in
    // node's full shape: errno 22, syscall cp, the source as the
    // path (the mirroring law; measured on node 18)
    let report = caught(&mut session, "fs.cpSync(root + '/sm', root + '/plain')");
    assert_eq!(
        report,
        format!("ERR_FS_EISDIR|22|cp|{}/sm", dir.path_string())
    );
}

#[test]
fn copy_file_refuses_to_overwrite_when_asked() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/a.txt', 'one'); \
             fs.writeFileSync(root + '/b.txt', 'two');",
        )
        .expect("the setup runs");
    // COPYFILE_EXCL: the error carries both paths
    let report = caught(
        &mut session,
        "fs.copyFileSync(root + '/a.txt', root + '/b.txt', fs.constants.COPYFILE_EXCL)",
    );
    assert_eq!(
        report,
        format!("EEXIST|-17|copyfile|{}/a.txt", dir.path_string())
    );
    let dest = text(
        &mut session,
        "'' + (function () { \
             try { fs.copyFileSync(root + '/a.txt', root + '/b.txt', fs.constants.COPYFILE_EXCL); } \
             catch (e) { return e.dest; } })()",
    );
    assert_eq!(dest, format!("{}/b.txt", dir.path_string()));
    // without it, the copy overwrites
    session
        .eval("fs.copyFileSync(root + '/a.txt', root + '/b.txt');")
        .expect("the plain copy runs");
    assert_eq!(
        text(&mut session, "fs.readFileSync(root + '/b.txt', 'utf8')"),
        "one"
    );
}

#[test]
fn the_link_and_path_errors_carry_their_shapes() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/l.txt', 'x');")
        .expect("the setup runs");
    // a hard link onto an existing name: both paths ride the error
    session
        .eval("fs.linkSync(root + '/l.txt', root + '/l2.txt');")
        .expect("the first link runs");
    let report = caught(
        &mut session,
        "fs.linkSync(root + '/l.txt', root + '/l2.txt')",
    );
    assert_eq!(
        report,
        format!("EEXIST|-17|link|{}/l.txt", dir.path_string())
    );
    // a missing path: Node's realpath failure is the walk's own lstat
    let real = caught(&mut session, "fs.realpathSync(root + '/absent')");
    assert_eq!(
        real,
        format!("ENOENT|-2|lstat|{}/absent", dir.path_string())
    );
    // readlink's own syscall
    let link_report = caught(&mut session, "fs.readlinkSync(root + '/absent')");
    assert_eq!(
        link_report,
        format!("ENOENT|-2|readlink|{}/absent", dir.path_string())
    );
}

#[test]
fn rmdir_of_a_full_directory_answers_enotempty() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/full-dir'); \
             fs.writeFileSync(root + '/full-dir/keep.txt', 'x');",
        )
        .expect("the setup runs");
    let report = caught(&mut session, "fs.rmdirSync(root + '/full-dir')");
    assert_eq!(
        report,
        format!("ENOTEMPTY|-39|rmdir|{}/full-dir", dir.path_string())
    );
    // the tree survives
    holds(
        &mut session,
        "fs.existsSync(root + '/full-dir/keep.txt') === true",
    );
}

#[test]
fn the_blank_constructors_answer_node_blanks() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/s.txt', 'x');")
        .expect("the setup runs");
    // Node's blank Stats: every field undefined, the methods false
    holds(&mut session, "fs.Stats().mode === undefined");
    holds(&mut session, "fs.Stats().isFile() === false");
    holds(&mut session, "fs.Stats().isDirectory() === false");
    holds(&mut session, "fs.Dirent().name === undefined");
    holds(&mut session, "fs.Dirent().isSymbolicLink() === false");
    // a real one still answers
    holds(
        &mut session,
        "fs.statSync(root + '/s.txt').isFile() === true",
    );
}

#[test]
fn rm_force_ignores_a_missing_path() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.writeFileSync(root + '/f.txt', 'x'); globalThis.out = '' + (fs.rmSync(root + '/gone.txt', {force: true}) === undefined) + ' ' + (fs.rmSync(root + '/f.txt', {force: true}) === undefined);",
        )
        .expect("the forced rms run");
    let answer = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the answer");
    assert_eq!(answer, "true true");
    // a forced rm of a missing file is still nothing
    holds(
        &mut session,
        "fs.rmSync(root + '/f.txt', {force: true}) === undefined",
    );
}

#[test]
fn a_flag_node_does_not_spell_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a value error: no errno, no syscall, no path — and Node's message
    let report = caught(&mut session, "fs.openSync(root + '/f', 'zz')");
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.openSync(root + '/f', 'zz'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(message, "The argument 'flags' is invalid. Received 'zz'");
    // nothing was opened for it
    holds(&mut session, "fs.existsSync(root + '/f') === false");
}

#[test]
fn the_flags_node_spells_open_as_it_says() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // every spelling Node takes: with the file there, or made by the flag
    let taken = [
        "r", "rs", "sr", "r+", "rs+", "sr+", "w", "w+", "a", "a+", "as", "sa", "as+", "sa+",
    ];
    let taken_new = ["wx", "xw", "wx+", "xw+", "ax", "xa", "ax+", "xa+"];
    // and what Node says to the rest
    let refused = ["w+x", "rx", "z", "x", "+", "", "R", "r++", "rw"];
    for (i, flag) in taken.iter().enumerate() {
        holds(
            &mut session,
            &format!(
                "(function () {{ try {{ var p = root + '/taken-{i}'; fs.writeFileSync(p, 'x'); \
                 var fd = fs.openSync(p, '{flag}'); fs.closeSync(fd); return true; }} \
                 catch (e) {{ return e.code; }} }})() === true"
            ),
        );
    }
    for (i, flag) in taken_new.iter().enumerate() {
        holds(
            &mut session,
            &format!(
                "(function () {{ try {{ var fd = fs.openSync(root + '/new-{i}', '{flag}'); \
                 fs.closeSync(fd); return true; }} catch (e) {{ return e.code; }} }})() === true"
            ),
        );
    }
    for (i, flag) in refused.iter().enumerate() {
        let report = caught(
            &mut session,
            &format!("fs.openSync(root + '/refused-{i}', '{flag}')"),
        );
        assert_eq!(
            report, "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined",
            "'{flag}'"
        );
    }
}

#[test]
fn a_number_of_flag_bits_out_of_the_kernel_s_range_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.openSync(root + '/f', 4294967296)");
    assert_eq!(report, "ERR_OUT_OF_RANGE|undefined|undefined|undefined");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.openSync(root + '/f', 4294967296); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"flags\" is out of range. It must be >= -2147483648 && <= 2147483647. Received 4294967296"
    );
    // nothing named is r: the argument absent, or null or undefined in its place
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/f', 'x'); \
         fs.closeSync(fs.openSync(root + '/f')); \
         fs.closeSync(fs.openSync(root + '/f', null)); \
         fs.closeSync(fs.openSync(root + '/f', undefined)); return true; })()",
    );
}

#[test]
fn a_write_puts_its_string_in_its_encoding() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the data, the encoding argument, and the bytes that must be written
    let cases: [(&str, &str, &str); 16] = [
        ("'hi'", "", "104,105"),
        ("'a\\u00e9'", "'utf8'", "97,195,169"),
        ("'a\\u00e9\\u20ac'", "'latin1'", "97,233,172"),
        ("'a\\u00e9\\u20ac'", "'binary'", "97,233,172"),
        ("'a\\u00e9\\u20ac'", "'ascii'", "97,233,172"),
        ("'Nff/AEE='", "'base64'", "53,247,255,0,65"),
        ("'Nff/AEE'", "'base64'", "53,247,255,0,65"),
        ("'N!ff/AEE='", "'base64'", "53,247,255,0,65"),
        ("'-_-_'", "'base64'", "251,255,191"),
        ("'35f7ff0041'", "'hex'", "53,247,255,0,65"),
        ("'35f7ff004'", "'hex'", "53,247,255,0"),
        ("'35f7zz0041'", "'hex'", "53,247"),
        ("'35 f7'", "'hex'", "53"),
        ("'35f7'", "{encoding: 'hex'}", "53,247"),
        ("'hi'", "{encoding: ''}", "104,105"),
        // an array of bytes is written as it is, whatever the encoding
        ("[0x35, 0xf7]", "'hex'", "53,247"),
    ];
    for (data, encoding, bytes) in cases {
        let argument = if encoding.is_empty() {
            String::new()
        } else {
            format!(", {encoding}")
        };
        let wrote = text(
            &mut session,
            &format!(
                "(function () {{ fs.writeFileSync(root + '/w', {data}{argument}); \
                 return fs.readFileSync(root + '/w').join(','); }})()"
            ),
        );
        assert_eq!(wrote, bytes, "{data} in {encoding}");
    }
}

#[test]
fn an_encoding_that_is_not_one_is_refused_on_a_write() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.writeFileSync(root + '/w', 'hi', 'bogus')");
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    // a string third argument is an encoding, never a flag
    let report = caught(&mut session, "fs.writeFileSync(root + '/w', 'x', 'wx')");
    assert_eq!(
        report,
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    // and nothing was written
    holds(&mut session, "fs.existsSync(root + '/w') === false");
}

#[test]
fn write_sync_takes_its_encoding_after_the_position() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let written = answer(
        &mut session,
        "(function () { var fd = fs.openSync(root + '/w', 'w'); \
         var n = fs.writeSync(fd, '4142', undefined, 'hex'); fs.closeSync(fd); return n; })() === 2",
    );
    assert_eq!(written, YES);
    let bytes = text(&mut session, "fs.readFileSync(root + '/w').join(',')");
    assert_eq!(bytes, "65,66");
}

#[test]
fn a_type_error_names_what_it_received() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    // Node's words for a path that is an object, and for options that are a number
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync({}); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"path\" argument must be of type string or an instance of Buffer or URL. Received an instance of Object"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(root + '/f', 42); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"options\" argument must be one of type string or object. Received type number (42)"
    );
    // and for an options property that is not the boolean Node insists on
    let message = text(
        &mut session,
        "'' + (function () { try { fs.mkdirSync(root + '/m', {recursive: 0}); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"options.recursive\" property must be of type boolean. Received type number (0)"
    );
}

#[test]
fn a_flag_that_is_not_a_whole_number_is_out_of_range() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let report = caught(&mut session, "fs.openSync(root + '/f', 1.5)");
    assert_eq!(report, "ERR_OUT_OF_RANGE|undefined|undefined|undefined");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.openSync(root + '/f', 1.5); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"flags\" is out of range. It must be an integer. Received 1.5"
    );
    // a large round one is written with the separators Node puts in it
    let message = text(
        &mut session,
        "'' + (function () { try { fs.openSync(root + '/f', 1e10); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"flags\" is out of range. It must be >= -2147483648 && <= 2147483647. Received 10_000_000_000"
    );
}

#[test]
fn a_mode_is_a_number_or_a_string_of_octal_digits() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a string of octal digits is the mode it spells
    holds(
        &mut session,
        "(function () { fs.closeSync(fs.openSync(root + '/a', 'w', '640')); \
         return (fs.statSync(root + '/a').mode & 0o777) === 0o640; })()",
    );
    // the `0o` spelling is not, and nor are the digits 8 and 9
    for (name, mode) in [("b", "0o640"), ("c", "8"), ("d", "x")] {
        let message = text(
            &mut session,
            &format!(
                "'' + (function () {{ try {{ fs.openSync(root + '/{name}', 'w', '{mode}'); }} catch (e) {{ return e.message; }} }})()"
            ),
        );
        assert_eq!(
            message,
            format!("The argument 'mode' must be a 32-bit unsigned integer or an octal string. Received '{mode}'")
        );
    }
    // a number that is not whole, or out of range
    for (number, expected) in [
        (1.5, "It must be an integer. Received 1.5"),
        (-1.0, "It must be >= 0 && <= 4294967295. Received -1"),
    ] {
        let report = caught(
            &mut session,
            &format!("fs.openSync(root + '/n', 'w', {number})"),
        );
        assert_eq!(report, "ERR_OUT_OF_RANGE|undefined|undefined|undefined");
        let message = text(
            &mut session,
            &format!(
                "'' + (function () {{ try {{ fs.openSync(root + '/n', 'w', {number}); }} catch (e) {{ return e.message; }} }})()"
            ),
        );
        assert_eq!(
            message,
            format!("The value of \"mode\" is out of range. {expected}")
        );
    }
    // a boolean is not a number; in a write's options the error speaks of the argument
    let message = text(
        &mut session,
        "'' + (function () { try { fs.chmodSync(root + '/a', true); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"mode\" argument must be of type number. Received type boolean (true)"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.writeFileSync(root + '/a', 'x', {mode: '0o600'}); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The argument 'mode' must be a 32-bit unsigned integer or an octal string. Received '0o600'"
    );
}

#[test]
fn a_descriptor_an_id_and_a_length_must_be_whole_numbers() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    // a fraction is out of range; a string or null is not a number at all
    assert_eq!(
        caught(&mut session, "fs.closeSync(1.5)"),
        "ERR_OUT_OF_RANGE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.closeSync('x')"),
        "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.closeSync(null)"),
        "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.chownSync(root + '/f', 0.5, 0)"),
        "ERR_OUT_OF_RANGE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.chownSync(root + '/f', '0', 0)"),
        "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.truncateSync(root + '/f', 1.5)"),
        "ERR_OUT_OF_RANGE|undefined|undefined|undefined"
    );
    // Node opens the file before it looks at the length: an absent one
    // is the open's failure, whatever the length says
    assert_eq!(
        caught(&mut session, "fs.truncateSync(root + '/absent', 1.5)"),
        format!("ENOENT|-2|open|{}/absent", dir.path_string())
    );
    // a length that names nothing is zero; null, as Node counts it, is not nothing
    assert_eq!(
        caught(&mut session, "fs.truncateSync(root + '/f', null)"),
        "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.truncateSync(root + '/f', null); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"len\" argument must be of type number. Received null"
    );
}

#[test]
fn a_time_is_seconds_a_fraction_of_them_a_date_or_a_numeric_string() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    // a fraction of a second is kept
    holds(
        &mut session,
        "(function () { fs.utimesSync(root + '/f', 12345.5, 54321.25); \
         var s = fs.statSync(root + '/f'); \
         return s.atimeMs === 12345500 && s.mtimeMs === 54321250; })()",
    );
    // a date is its time; a numeric string is seconds
    holds(
        &mut session,
        "(function () { var when = new Date(981173106000); \
         fs.utimesSync(root + '/f', when, when); return fs.statSync(root + '/f').mtimeMs === 981173106000; })()",
    );
    holds(
        &mut session,
        "(function () { fs.utimesSync(root + '/f', '12345.5', '54321'); \
         var s = fs.statSync(root + '/f'); \
         return s.atimeMs === 12345500 && s.mtimeMs === 54321000; })()",
    );
    // what is no time at all is a type error, in Node's words
    for (given, expected) in [
        ("NaN", "type number (NaN)"),
        ("Infinity", "type number (Infinity)"),
        ("'x'", "type string ('x')"),
        ("null", "null"),
    ] {
        let report = caught(
            &mut session,
            &format!("fs.utimesSync(root + '/f', {given}, 1)"),
        );
        assert_eq!(report, "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined");
        let message = text(
            &mut session,
            &format!(
                "'' + (function () {{ try {{ fs.utimesSync(root + '/f', {given}, 1); }} catch (e) {{ return e.message; }} }})()"
            ),
        );
        assert_eq!(
            message,
            format!("The \"time\" argument must be an instance of Date or an Time in seconds. Received {expected}")
        );
    }
}

#[test]
fn a_boolean_option_must_be_a_boolean_and_with_file_types_is_truthy() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    let message = text(
        &mut session,
        "'' + (function () { try { fs.rmSync(root + '/nope', {force: 0}); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"options.force\" property must be of type boolean. Received type number (0)"
    );
    let report = caught(
        &mut session,
        "fs.rmdirSync(root + '/nope', {recursive: 'yes'})",
    );
    assert_eq!(report, "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined");
    // withFileTypes is not held to that: any truthy value makes Dirents
    holds(
        &mut session,
        "(function () { fs.mkdirSync(root + '/d'); fs.writeFileSync(root + '/d/x', 'x'); \
         var listed = fs.readdirSync(root + '/d', {withFileTypes: 1}); \
         return listed.length === 1 && typeof listed[0].isFile === 'function' && listed[0].isFile(); })()",
    );
    // and readdir reads its names in the encoding it is given
    holds(
        &mut session,
        "fs.readdirSync(root + '/d', 'hex').join(',') === '78'",
    );
    let report = caught(&mut session, "fs.readdirSync(root + '/d', 42)");
    assert_eq!(report, "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined");
}

#[test]
fn a_descriptor_stands_in_a_paths_place() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "abcdef").expect("the file is written");

    // a read starts where the descriptor sits and leaves it at the end
    holds(
        &mut session,
        "(function () { var fd = fs.openSync(root + '/f', 'r'); \
         var first = fs.readFileSync(fd, 'utf8'); var second = fs.readFileSync(fd, 'utf8'); \
         fs.closeSync(fd); return first === 'abcdef' && second === ''; })()",
    );
    // a write goes where the descriptor sits, and truncates nothing
    holds(
        &mut session,
        "(function () { var fd = fs.openSync(root + '/f', 'r+'); \
         fs.writeFileSync(fd, 'XY'); fs.closeSync(fd); \
         return fs.readFileSync(root + '/f', 'utf8') === 'XYcdef'; })()",
    );
    // the flag is not looked at through a descriptor — save in `utf8`,
    // the spelling Node takes its own path for, where it is checked
    holds(
        &mut session,
        "(function () { var fd = fs.openSync(root + '/f', 'r+'); \
         fs.writeFileSync(fd, 'Z', { flag: 'zz' }); fs.closeSync(fd); \
         return fs.readFileSync(root + '/f', 'utf8') === 'ZYcdef'; })()",
    );
    assert_eq!(
        caught(
            &mut session,
            "fs.writeFileSync(fs.openSync(root + '/f', 'r+'), 'Z', { flag: 'zz', encoding: 'utf8' })"
        ),
        "ERR_INVALID_ARG_VALUE|undefined|undefined|undefined"
    );
    // a number that is no open file's: the fstat Node sizes its read with,
    // or the read itself on its `utf8` path
    assert_eq!(
        caught(&mut session, "fs.readFileSync(999)"),
        "EBADF|-9|fstat|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.readFileSync(999, 'utf8')"),
        "EBADF|-9|read|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.readFileSync(-1)"),
        "ERR_OUT_OF_RANGE|undefined|undefined|undefined"
    );
    assert_eq!(
        caught(&mut session, "fs.writeFileSync(-1, 'x')"),
        "EBADF|-9|write|undefined"
    );
    // a number that is not a C int's integer is no path either
    assert_eq!(
        caught(&mut session, "fs.readFileSync(1.5)"),
        "ERR_INVALID_ARG_TYPE|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(2147483648); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"path\" argument must be of type string or an instance of Buffer or URL. Received type number (2147483648)"
    );
}

#[test]
fn an_encoding_is_what_node_takes_by_name() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the two-byte encodings: a unit is two bytes, a pair of surrogates two units
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/w', 'a\\u20ac\\ud83d\\ude00z', 'utf16le'); \
         return fs.readFileSync(root + '/w', 'hex') === '6100ac203dd800de7a00'; })()",
    );
    holds(
        &mut session,
        "fs.readFileSync(root + '/w', 'ucs2') === 'a\\u20ac\\ud83d\\ude00z'",
    );
    // a last byte without a partner makes nothing
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/odd', [0x61, 0x00, 0xe9]); \
         return fs.readFileSync(root + '/odd', 'ucs2') === 'a'; })()",
    );
    // `buffer` names the bytes; a whole file is refused in it
    holds(
        &mut session,
        "(function () { fs.mkdirSync(root + '/e'); fs.writeFileSync(root + '/e/ab', 'x'); \
         return fs.readdirSync(root + '/e', 'buffer')[0].join(',') === '97,98'; })()",
    );
    assert_eq!(
        caught(&mut session, "fs.readFileSync(root + '/w', 'buffer')"),
        "ERR_UNKNOWN_ENCODING|undefined|undefined|undefined"
    );
    // an empty file is an empty answer, whatever the encoding
    std::fs::write(dir.path().join("empty"), "").expect("the empty file");
    holds(
        &mut session,
        "fs.readFileSync(root + '/empty', 'buffer') === ''",
    );
    // a name Node does not know is refused in its words, in any capitalisation
    // of one it does
    holds(
        &mut session,
        "fs.readFileSync(root + '/w', 'UTF16LE').length === 5",
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(root + '/w', 'utf16be'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The argument 'encoding' is invalid encoding. Received 'utf16be'"
    );
    // the digits of a text are read off its characters: every
    // character that is no digit is skipped — a surrogate pair among
    // them — and `=` alone ends them. (Node changed this between
    // builds of 24: the runner image that rolled on 2026-12-16 skips,
    // and this engine follows it; node 18 and 24.22.3 stopped at the
    // first character that was no digit, and `ab\ud83d\ude00cd` made
    // one byte `69` there)
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/b', 'ab\\ud83d\\ude00cd', 'base64'); \
         return fs.readFileSync(root + '/b', 'hex') === '69b71d'; })()",
    );
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/h', '6162zz', 'hex'); \
         return fs.readFileSync(root + '/h', 'utf8') === 'ab'; })()",
    );
}

#[test]
fn a_copy_follows_its_options() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    session
        .eval(
            "fs.mkdirSync(root + '/src'); fs.writeFileSync(root + '/src/a', 'a'); \
             fs.writeFileSync(root + '/there', 'old');",
        )
        .expect("the setup runs");

    // force is on unless turned off
    holds(
        &mut session,
        "(function () { fs.cpSync(root + '/src/a', root + '/there'); \
         return fs.readFileSync(root + '/there', 'utf8') === 'a'; })()",
    );
    holds(
        &mut session,
        "(function () { fs.writeFileSync(root + '/there', 'old'); \
         fs.cpSync(root + '/src/a', root + '/there', { force: false }); \
         return fs.readFileSync(root + '/there', 'utf8') === 'old'; })()",
    );
    // what cannot be overwritten is refused in Node's own words
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/src/a', root + '/there', { force: false, errorOnExist: true })"
        ),
        format!("ERR_FS_CP_EEXIST|17|cp|{}/there", dir.path_string())
    );
    // the mirroring law: node's own shape — errno 20, syscall cp,
    // the destination as the path (measured on node 18)
    assert_eq!(
        caught(&mut session, "fs.cpSync(root + '/src/a', root + '/src')"),
        format!("ERR_FS_CP_NON_DIR_TO_DIR|20|cp|{}/src", dir.path_string())
    );
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/src', root + '/src/inside', { recursive: true })"
        ),
        format!("ERR_FS_CP_EINVAL|22|cp|{}/src/inside", dir.path_string())
    );
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/src', root + '/x', { dereference: true, verbatimSymlinks: true })"
        ),
        "ERR_INCOMPATIBLE_OPTION_PAIR|undefined|undefined|undefined"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/src/a', root + '/y', { filter: 1 }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"options.filter\" property must be of type function. Received type number (1)"
    );
    // a link's target is made absolute unless asked for as it stands
    holds(
        &mut session,
        "(function () { fs.symlinkSync('a', root + '/src/link'); \
         fs.cpSync(root + '/src/link', root + '/copy'); \
         return fs.readlinkSync(root + '/copy') === root + '/src/a'; })()",
    );
    holds(
        &mut session,
        "(function () { fs.cpSync(root + '/src/link', root + '/verbatim', { verbatimSymlinks: true }); \
         return fs.readlinkSync(root + '/verbatim') === 'a'; })()",
    );
    // a destination's missing parents are made
    holds(
        &mut session,
        "(function () { fs.cpSync(root + '/src/a', root + '/made/here/a'); \
         return fs.readFileSync(root + '/made/here/a', 'utf8') === 'a'; })()",
    );
    // the filter is asked for the source and for everything below a directory
    holds(
        &mut session,
        "(function () { fs.rmSync(root + '/dest', { recursive: true, force: true }); \
         fs.cpSync(root + '/src', root + '/dest', { recursive: true, filter: function (src) { return src !== root + '/src/a'; } }); \
         return fs.existsSync(root + '/dest/a') === false && fs.existsSync(root + '/dest/link'); })()",
    );
    // what the filter throws is what the script catches
    let thrown = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/src/a', root + '/z', { filter: function () { throw new Error('refused by the filter'); } }); return 'nothing'; } catch (e) { return e.message; } })()",
    );
    assert_eq!(thrown, "refused by the filter");
    holds(&mut session, "fs.existsSync(root + '/z') === false");
}

#[test]
fn a_copy_of_links_refuses_as_node_refuses() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/d/inner', { recursive: true }); \
             fs.writeFileSync(root + '/d/inner/f', 'x'); \
             fs.writeFileSync(root + '/f', 'y'); \
             fs.symlinkSync(root + '/f', root + '/lf'); \
             fs.symlinkSync(root + '/f', root + '/lf2'); \
             fs.symlinkSync(root + '/d/inner/f', root + '/lfile-in-d'); \
             fs.symlinkSync(root + '/d', root + '/ld'); \
             fs.symlinkSync(root + '/d/inner', root + '/linner'); \
             fs.symlinkSync(root + '/d', root + '/ld2'); \
             fs.symlinkSync(root + '/nowhere', root + '/dang');",
        )
        .expect("the tree of links is made");

    // two links onto the same target: node refuses the copy as one
    // into itself, whatever the target is (measured on node 18: both
    // the directory target and the file one)
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/ld2', root + '/ld', { recursive: true })"
        ),
        format!("ERR_FS_CP_EINVAL|22|cp|{}/ld", dir.path_string())
    );
    assert_eq!(
        caught(&mut session, "fs.cpSync(root + '/lf', root + '/lf2')"),
        format!("ERR_FS_CP_EINVAL|22|cp|{}/lf2", dir.path_string())
    );
    // a directory's target onto a link into that directory: the most
    // up-to-date node refuses here — its checks stat the source
    // followed, the destination as lstat sees it (measured on CI) —
    // where node 18 answered EINVAL from its link checks; the newest
    // is the spec (ruled 2026-12-18; M37)
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/ld', root + '/linner', { recursive: true })"
        ),
        format!(
            "ERR_FS_CP_DIR_TO_NON_DIR|21|cp|{}/linner",
            dir.path_string()
        )
    );
    // a link whose target sits inside the destination link's target:
    // the refusal that keeps the copy from unlinking its own source
    assert_eq!(
        caught(
            &mut session,
            "fs.cpSync(root + '/lfile-in-d', root + '/ld', { recursive: true })"
        ),
        format!(
            "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY|22|cp|{}/ld",
            dir.path_string()
        )
    );
    // the message of the same-target refusal: the most up-to-date node
    // counts both paths followed and names the same file — node 18
    // named the into-itself wording from its link checks; the newest
    // is the spec (M37)
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/ld2', root + '/ld', { recursive: true }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Invalid src or dest: cp returned EINVAL (src and dest cannot be the same) {}/ld",
            dir.path_string()
        )
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/lfile-in-d', root + '/ld', { recursive: true }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Cannot overwrite symlink in subdirectory of self: cp returned EINVAL (cannot overwrite {}/d with {}/d/inner/f) {}/ld",
            dir.path_string(),
            dir.path_string(),
            dir.path_string()
        )
    );
}

#[test]
fn a_copy_of_the_same_file_by_its_inode_is_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/f', 'y');")
        .expect("the file is made");
    // a hardlink: the same file by its inode, another name for it
    std::fs::hard_link(dir.path().join("f"), dir.path().join("fhard")).expect("the hardlink");
    std::os::unix::fs::symlink(dir.path().join("f"), dir.path().join("lf")).expect("the link");

    // node refuses the same file twice over by its inode — a hardlink
    // counts, a link does not (measured on node 18)
    assert_eq!(
        caught(&mut session, "fs.cpSync(root + '/f', root + '/fhard')"),
        format!("ERR_FS_CP_EINVAL|22|cp|{}/fhard", dir.path_string())
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/f', root + '/fhard'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Invalid src or dest: cp returned EINVAL (src and dest cannot be the same) {}/fhard",
            dir.path_string()
        )
    );
    // a link to the file itself: the most up-to-date node counts both
    // paths followed and refuses — node 18 went on and replaced the
    // link, and the newest is the spec (ruled 2026-12-18; M37)
    assert_eq!(
        caught(&mut session, "fs.cpSync(root + '/f', root + '/lf')"),
        format!("ERR_FS_CP_EINVAL|22|cp|{}/lf", dir.path_string())
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/f', root + '/lf'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Invalid src or dest: cp returned EINVAL (src and dest cannot be the same) {}/lf",
            dir.path_string()
        )
    );
    holds(
        &mut session,
        "fs.lstatSync(root + '/lf').isSymbolicLink() === true",
    );
    // a link that leads nowhere is removed and replaced, not written
    // through (measured: node's unlink-then-copy)
    session
        .eval("fs.symlinkSync(root + '/nowhere', root + '/dang');")
        .expect("the dangling link is made");
    holds(
        &mut session,
        "(function () { fs.cpSync(root + '/f', root + '/dang'); \
         return fs.readFileSync(root + '/dang', 'utf8') === 'y' \
           && fs.lstatSync(root + '/dang').isSymbolicLink() === false; })()",
    );
}

#[test]
fn a_copy_of_a_device_or_a_socket_is_node_s_own_answer() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a device copies as it copies a file: its bytes, with its own
    // mode (measured on node 18: /dev/null becomes an empty 0666 file)
    holds(
        &mut session,
        "(function () { fs.cpSync('/dev/null', root + '/nullcopy'); \
         return fs.readFileSync(root + '/nullcopy', 'utf8') === '' \
           && (fs.statSync(root + '/nullcopy').mode & 0o777) === 0o666; })()",
    );
    // a socket is not copied: its own refusal, node's own shape
    // (measured on node 18: ERR_FS_CP_SOCKET, errno 22, syscall cp,
    // the destination as the path)
    let socket = dir.path().join("sock");
    // held: dropping the listener would take the socket file with it
    let held = std::os::unix::net::UnixListener::bind(&socket).expect("the socket is bound");
    let _held = held;
    let socket = socket.to_string_lossy().into_owned();
    assert_eq!(
        caught(
            &mut session,
            &format!("fs.cpSync({socket:?}, root + '/plain')")
        ),
        format!("ERR_FS_CP_SOCKET|22|cp|{}/plain", dir.path_string())
    );
    let message = text(
        &mut session,
        &format!(
            "'' + (function () {{ try {{ fs.cpSync({socket:?}, root + '/plain'); }} catch (e) {{ return e.message; }} }})()"
        ),
    );
    assert_eq!(
        message,
        format!(
            "Cannot copy a socket file: cp returned EINVAL (cannot copy a socket file: {}/plain) {}/plain",
            dir.path_string(),
            dir.path_string()
        )
    );
}

#[test]
fn a_copy_refusals_message_is_node_s_own_wording() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval(
            "fs.mkdirSync(root + '/d'); \
             fs.writeFileSync(root + '/f', 'y'); \
             fs.writeFileSync(root + '/g', 'z'); \
             fs.mkdirSync(root + '/d/inner', { recursive: true });",
        )
        .expect("the tree is made");

    // each refusal's message, whole, as node says it (measured on
    // node 18, the mirroring law's own record)
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/f', root + '/d'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Cannot overwrite non-directory with directory: cp returned ENOTDIR (cannot overwrite non-directory {}/f with directory {}/d) {}/d",
            dir.path_string(),
            dir.path_string(),
            dir.path_string()
        )
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/d', root + '/f'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Cannot overwrite directory with non-directory: cp returned EISDIR (cannot overwrite directory {}/d with non-directory {}/f) {}/f",
            dir.path_string(),
            dir.path_string(),
            dir.path_string()
        )
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/d', root + '/d/inner', { recursive: true }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Invalid src or dest: cp returned EINVAL (cannot copy {}/d to a subdirectory of self {}/d/inner) {}/d/inner",
            dir.path_string(),
            dir.path_string(),
            dir.path_string()
        )
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/f', root + '/g', { errorOnExist: true, force: false }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Target already exists: cp returned EEXIST ({} already exists) {}",
            dir.path().join("g").to_string_lossy(),
            dir.path().join("g").to_string_lossy()
        )
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.cpSync(root + '/d', root + '/plain'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        format!(
            "Path is a directory: cp returned EISDIR ({} is a directory (not copied)) {}",
            dir.path().join("d").to_string_lossy(),
            dir.path().join("d").to_string_lossy()
        )
    );
}

#[test]
fn a_large_number_on_an_error_is_separated_as_node_separates_it() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    // beyond an unsigned int, every third character is separated
    let message = text(
        &mut session,
        "'' + (function () { try { fs.chownSync(root + '/f', 68719476735, 0); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"uid\" is out of range. It must be >= -1 && <= 4294967295. Received 68_719_476_735"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.chownSync(root + '/f', 1e21, 0); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"uid\" is out of range. It must be >= -1 && <= 4294967295. Received 1e_+21"
    );
    // within one, nothing is separated — and never in a type error
    let message = text(
        &mut session,
        "'' + (function () { try { fs.chownSync(root + '/f', 4294967296, 0); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"uid\" is out of range. It must be >= -1 && <= 4294967295. Received 4294967296"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.readFileSync(68719476735); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"path\" argument must be of type string or an instance of Buffer or URL. Received type number (68719476735)"
    );
}

#[test]
fn a_stat_time_keeps_the_fraction_of_a_millisecond() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    holds(
        &mut session,
        "(function () { fs.utimesSync(root + '/f', 0.0000005, 0.0000005); \
         return fs.statSync(root + '/f').mtimeMs === 0.0005; })()",
    );
}

#[test]
fn a_time_is_read_as_node_reads_it() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    // a negative number is now; a negative text is the time it spells
    holds(
        &mut session,
        "(function () { var before = Date.now(); fs.utimesSync(root + '/f', -1, -1); \
         return fs.statSync(root + '/f').mtimeMs >= before - 1000; })()",
    );
    holds(
        &mut session,
        "(function () { fs.utimesSync(root + '/f', '-5', '-5'); \
         return fs.statSync(root + '/f').mtimeMs === -5000; })()",
    );
    // a text that reads as a number, in any of JavaScript's spellings
    holds(
        &mut session,
        "(function () { fs.utimesSync(root + '/f', '0x10', '1e3'); \
         return fs.statSync(root + '/f').atimeMs === 16000 && fs.statSync(root + '/f').mtimeMs === 1000000; })()",
    );
    // one that does not is received as the text it is
    let message = text(
        &mut session,
        "'' + (function () { try { fs.utimesSync(root + '/f', 'NaN', 1); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"time\" argument must be an instance of Date or an Time in seconds. Received type string ('NaN')"
    );
    // the calls name their times differently
    let message = text(
        &mut session,
        "'' + (function () { try { fs.futimesSync(999, 'x', 1); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"atime\" argument must be an instance of Date or an Time in seconds. Received type string ('x')"
    );
}

#[test]
fn the_removers_check_their_options_as_node_does() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    session
        .eval(
            "fs.writeFileSync(root + '/file', 'f'); fs.mkdirSync(root + '/full'); \
             fs.writeFileSync(root + '/full/keep', 'k');",
        )
        .expect("the setup runs");

    let message = text(
        &mut session,
        "'' + (function () { try { fs.rmSync(root + '/file', 'x'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The \"options\" argument must be of type object. Received type string ('x')"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.rmSync(root + '/file', { maxRetries: -1 }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"options.maxRetries\" is out of range. It must be >= 0 && <= 4294967295. Received -1"
    );
    // a directory without recursive is the one error whose errno Node
    // gives as it is
    assert_eq!(
        caught(&mut session, "fs.rmSync(root + '/full', { force: true })"),
        format!("ERR_FS_EISDIR|21|rm|{}/full", dir.path_string())
    );
    // with recursive, a file unlinks — and rmdir's recursive refuses it
    assert_eq!(
        caught(
            &mut session,
            "fs.rmdirSync(root + '/file', { recursive: true })"
        ),
        format!("ENOTDIR|-20|rmdir|{}/file", dir.path_string())
    );
    holds(
        &mut session,
        "fs.rmSync(root + '/file', { recursive: true }) === undefined",
    );
    holds(&mut session, "fs.existsSync(root + '/file') === false");
    // a missing path is the lookup's own error
    assert_eq!(
        caught(&mut session, "fs.rmSync(root + '/absent')"),
        format!("ENOENT|-2|lstat|{}/absent", dir.path_string())
    );
}

#[test]
fn a_mode_a_link_type_and_an_access_mode_are_checked_first() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "hello").expect("the file is written");

    let message = text(
        &mut session,
        "'' + (function () { try { fs.mkdirSync({}, { mode: 1.5 }); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The value of \"options.mode\" is out of range. It must be an integer. Received 1.5"
    );
    let message = text(
        &mut session,
        "'' + (function () { try { fs.symlinkSync(42, root + '/l', 'x'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(
        message,
        "The argument 'type' must be one of: 'dir', 'file', 'junction', null, undefined. Received 'x'"
    );
    // the binding's own words for a mode it cannot take
    let message = text(
        &mut session,
        "'' + (function () { try { fs.accessSync(root + '/f', 'x'); } catch (e) { return e.message; } })()",
    );
    assert_eq!(message, "mode must be int32 or null/undefined");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.accessSync(root + '/f', 8); } catch (e) { return e.message; } })()",
    );
    assert_eq!(message, "mode is out of range: >= 0 && <= 7");
    let message = text(
        &mut session,
        "'' + (function () { try { fs.accessSync(root + '/f', NaN); } catch (e) { return e.message; } })()",
    );
    assert_eq!(message, "mode is out of range");
    // a length that is negative is zero
    holds(
        &mut session,
        "(function () { fs.truncateSync(root + '/f', -5); return fs.statSync(root + '/f').size === 0; })()",
    );
}

#[test]
fn a_copy_asks_the_filesystem_to_clone_as_its_mode_says() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);
    std::fs::write(dir.path().join("f"), "the content").expect("the file is written");
    std::fs::set_permissions(
        dir.path().join("f"),
        std::os::unix::fs::PermissionsExt::from_mode(0o640),
    )
    .expect("the mode is set");

    // whether this filesystem clones is its own: asked through the call,
    // as node's rule depends on the answer
    let clones = answer(
        &mut session,
        "(function () { try { fs.copyFileSync(root + '/f', root + '/ask', 4); return 1; } catch (e) { return 0; } })()",
    ) == YES;
    if clones {
        holds(
            &mut session,
            "fs.readFileSync(root + '/ask', 'utf8') === 'the content' && (fs.statSync(root + '/ask').mode & 0o777) === 0o640",
        );
    } else {
        // where it cannot, the forced clone is refused in node's words, and
        // nothing is left behind
        assert_eq!(
            caught(
                &mut session,
                "fs.copyFileSync(root + '/f', root + '/ask', 4)"
            ),
            format!("ENOTSUP|-95|copyfile|{}/f", dir.path_string())
        );
        holds(&mut session, "fs.existsSync(root + '/ask') === false");
    }
    // the clone that may fall back is a copy on any filesystem
    holds(
        &mut session,
        "(function () { fs.copyFileSync(root + '/f', root + '/may', 2); \
         return fs.readFileSync(root + '/may', 'utf8') === 'the content' && \
         (fs.statSync(root + '/may').mode & 0o777) === 0o640; })()",
    );
    // exclusive is seen to first, whatever else the mode asks
    session
        .eval("fs.writeFileSync(root + '/there', 'old');")
        .expect("the existing file is written");
    assert_eq!(
        caught(
            &mut session,
            "fs.copyFileSync(root + '/f', root + '/there', 3)"
        ),
        format!("EEXIST|-17|copyfile|{}/f", dir.path_string())
    );
    holds(
        &mut session,
        "fs.readFileSync(root + '/there', 'utf8') === 'old'",
    );
    // a directory is no destination
    session
        .eval("fs.mkdirSync(root + '/adir');")
        .expect("the directory is made");
    assert_eq!(
        caught(
            &mut session,
            "fs.copyFileSync(root + '/f', root + '/adir', 4)"
        ),
        format!("EISDIR|-21|copyfile|{}/f", dir.path_string())
    );
    // the bits are named
    holds(
        &mut session,
        "fs.constants.COPYFILE_FICLONE === 2 && fs.constants.COPYFILE_FICLONE_FORCE === 4",
    );
}

#[test]
fn a_failed_forced_clone_mirrors_node() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a filesystem that cannot clone: tmpfs (/dev/shm) is one — a
    // forced clone onto it fails ENOTSUP wherever the sources sit
    let no_clone = std::path::Path::new("/dev/shm");
    let scratch = no_clone.join("fs-clone-test");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("the tmpfs scratch");
    std::fs::write(scratch.join("src"), b"THE SOURCE").expect("the source");
    std::fs::write(scratch.join("target"), b"THE TARGET").expect("the target");
    std::os::unix::fs::symlink(scratch.join("target"), scratch.join("dest")).expect("the link");

    let src = scratch.join("src").to_string_lossy().into_owned();
    let dest = scratch.join("dest").to_string_lossy().into_owned();
    let target = scratch.join("target").to_string_lossy().into_owned();
    session
        .eval(&format!(
            "try {{ fs.copyFileSync({src:?}, {dest:?}, 4); }} catch (e) {{ globalThis.out = e.code + '|' + e.syscall; }}"
        ))
        .expect("the forced clone runs");
    let report = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the refusal");
    assert_eq!(report, "ENOTSUP|copyfile");

    // the mirroring law (M35): node, failing here, removes the link
    // and empties the file it pointed at — and so does this runtime,
    // the destruction included (M33's kindness is reverted)
    assert!(
        !std::fs::symlink_metadata(scratch.join("dest")).is_ok(),
        "the destination is gone, as node takes the link away"
    );
    let emptied = std::fs::read(&target).expect("the target is still a file");
    assert_eq!(
        emptied, b"",
        "the file it pointed at is emptied, as node empties it"
    );
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn a_plain_copy_still_truncates_through_a_link() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // a copy without the clone bits still goes through a link, as it
    // always did: the file it points at is overwritten, the link stays
    let scratch = dir.path().join("through");
    std::fs::create_dir_all(&scratch).expect("the scratch");
    std::fs::write(scratch.join("src"), b"NEW").expect("the source");
    std::fs::write(scratch.join("target"), b"OLD").expect("the target");
    std::os::unix::fs::symlink(scratch.join("target"), scratch.join("dest")).expect("the link");
    let src = scratch.join("src").to_string_lossy().into_owned();
    let dest = scratch.join("dest").to_string_lossy().into_owned();
    session
        .eval(&format!(
            "fs.copyFileSync({src:?}, {dest:?}); globalThis.out = fs.readFileSync({dest:?}, 'utf8');"
        ))
        .expect("the plain copy runs");
    let read = session
        .global_text("out")
        .expect("the host reads the property")
        .expect("the copy went through");
    assert_eq!(read, "NEW");
    assert!(std::fs::symlink_metadata(scratch.join("dest"))
        .expect("the link is still there")
        .file_type()
        .is_symlink());
}

#[test]
fn the_standard_streams_are_not_the_scripts() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    // the table never lends 0, 1 or 2: a call on one is refused, not
    // aliased to the first file it holds — a `saturating_sub` once
    // made `closeSync(0)` close the first open file (found in review,
    // 2026-12-16)
    session
        .eval(
            "fs.writeFileSync(root + '/held.txt', '12345'); \
             var fd = fs.openSync(root + '/held.txt', 'r');",
        )
        .expect("the setup runs");
    for small in [0, 1, 2] {
        let report = caught(&mut session, &format!("fs.fstatSync({small})"));
        assert_eq!(report, "EBADF|-9|fstat|undefined", "fd {small}");
        let written = caught(&mut session, &format!("fs.writeSync({small}, 'x')"));
        assert_eq!(written, "EBADF|-9|write|undefined", "fd {small}");
    }
    // the file the table does hold is untouched, and still readable
    holds(&mut session, "fs.fstatSync(fd).size === 5");
    holds(
        &mut session,
        "fs.readFileSync(root + '/held.txt', 'utf8') === '12345'",
    );
    // and a close of the small number closed nothing
    let report = caught(&mut session, "fs.closeSync(0)");
    assert_eq!(report, "EBADF|-9|close|undefined");
    holds(&mut session, "fs.fstatSync(fd).size === 5");
}

#[test]
fn flag_bits_outside_the_kernels_range_are_refused() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let engine = engine_on(dir.path());
    let mut session = rooted(dir.path(), &engine);

    session
        .eval("fs.writeFileSync(root + '/f.txt', 'x');")
        .expect("the setup runs");
    // beyond an int32, each way — a range error carries no syscall
    for bits in ["2147483648", "-2147483649"] {
        let report = caught(
            &mut session,
            &format!("fs.openSync(root + '/f.txt', {bits})"),
        );
        assert_eq!(
            report, "ERR_OUT_OF_RANGE|undefined|undefined|undefined",
            "{bits}"
        );
    }
    // the number as Node writes it: plain, for node separates only
    // past an unsigned int's width
    let message = text(
        &mut session,
        "'' + (function () { try { fs.openSync(root + '/f.txt', 2147483648); } catch (e) { return e.message; } })()",
    );
    assert!(
        message.contains("Received 2147483648"),
        "the number is written as Node writes it: {message}"
    );
}
