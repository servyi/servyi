// `cpSync` as Node 24 does it: each option, on a tree of its own. What
// a copy answers is printed as what holds afterwards — which paths
// exist, what they hold, where a link points against `root` — never as
// an absolute path. An argument error's message names no path: printed
// whole. Any other error: code, errno and syscall, and whether the path
// it names is the source or the destination.
var ARGUMENT_ERRORS = { ERR_INVALID_ARG_TYPE: 1, ERR_INVALID_ARG_VALUE: 1, ERR_OUT_OF_RANGE: 1, ERR_INCOMPATIBLE_OPTION_PAIR: 1 };
var report = function (e, src, dest) {
  // node's own copy refusals: node 18.19.1 throws them from JavaScript
  // with the errno, the syscall and the path; the checks node 24 moved
  // into C++ throw them bare — EEXIST stayed in JavaScript and carries
  // them, and ENOTSUP and EXDEV are the kernel's own and always do.
  // The code is the version-stable part of the family; the rest
  // compares only where the node at hand reports it, probed at the
  // suite's start (M36)
  if (!nodeReportsCopyErrno && (e.code === 'ERR_FS_CP_NON_DIR_TO_DIR' || e.code === 'ERR_FS_CP_EINVAL' || e.code === 'ERR_FS_CP_DIR_TO_NON_DIR' || e.code === 'ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY' || e.code === 'ERR_FS_EISDIR')) return e.code;
  // the rest of the family diverges across the generations in its own
  // shape: EEXIST is thrown by node 18 from the child file copy (the
  // path is the child's own), by node 24 at the directory; ENOTSUP and
  // EXDEV name copyfile on 18 and cp on 24 — code-only where node is
  // 18, compared whole where it is not
  if (!modernNode && (e.code === 'ERR_FS_CP_EEXIST' || e.code === 'ENOTSUP' || e.code === 'EXDEV')) return e.code;
  var said = e.code + ' | errno=' + e.errno + ' | syscall=' + e.syscall;
  // a message's wording is node-20+'s; before that, code only
  if (ARGUMENT_ERRORS[e.code] === 1) return modernNode ? said + ' | ' + e.message : said;
  return said + ' | path is ' + (e.path === dest ? 'the destination' : (e.path === src ? 'the source' : (e.path === undefined ? 'not given' : 'another path'))) + (e.dest === dest ? ' and the destination rides along' : '');
};
// each scenario builds its own tree under `root/s`, which is emptied first
var tree = function () {
  fs.rmSync(root + '/s', { recursive: true, force: true });
  fs.mkdirSync(root + '/s');
  return root + '/s';
};
var exists = function (path) { return fs.existsSync(path); };
var text = function (path) { return exists(path) ? fs.readFileSync(path, 'utf8') : '(absent)'; };
// whether a path is a link at all — a dangling one included
var link = function (path) { try { return fs.lstatSync(path).isSymbolicLink(); } catch (e) { return false; } };
// where a link points, told against the tree's own root: the expected
// target is given whole, for this engine has no string methods to cut
// a path with
var pointsTo = function (path, expected) {
  if (!link(path)) return '(no link)';
  var target = fs.readlinkSync(path);
  if (target === expected) return 'at the expected place';
  return 'somewhere else: ' + (target === t + '/one/f' ? 'the tree\'s one/f' : (target === t + '/one' ? 'the tree\'s one' : target));
};
var mode = function (path) { return exists(path) ? (fs.statSync(path).mode & 0o777) : -1; };
var directory = function (path) { return exists(path) && fs.statSync(path).isDirectory(); };
var file = function (path) { return exists(path) && !link(path) && fs.statSync(path).isFile(); };
var mtimeKept = function (path, seconds) { return fs.statSync(path).mtimeMs === seconds * 1000; };
var copy = function (label, src, dest, options) {
  try { fs.cpSync(src, dest, options); out(label + ' => ok'); }
  catch (e) { out(label + ' => ' + report(e, src, dest)); }
};

// --- a file. `force` is on unless turned off: what is there is replaced.
var t = tree();
fs.writeFileSync(t + '/f', 'old', { mode: 0o640 });
copy('a file to a new path', t + '/f', t + '/g');
out('  the copy holds the text: ' + (text(t + '/g') === 'old') + ', with the mode: ' + (mode(t + '/g') === 0o640));
fs.writeFileSync(t + '/g', 'other', { mode: 0o600 });
copy('a file to an existing file, no options', t + '/f', t + '/g');
out('  the existing file was replaced: ' + (text(t + '/g') === 'old') + ', with the mode: ' + (mode(t + '/g') === 0o640));
fs.writeFileSync(t + '/g', 'other');
copy('a file to an existing file, force off', t + '/f', t + '/g', { force: false });
out('  the existing file kept its text: ' + (text(t + '/g') === 'other'));
copy('a file to an existing file, force off and errorOnExist', t + '/f', t + '/g', { force: false, errorOnExist: true });
out('  the existing file kept its text: ' + (text(t + '/g') === 'other'));
copy('a file to an existing file, errorOnExist alone', t + '/f', t + '/g', { errorOnExist: true });
out('  the existing file was replaced: ' + (text(t + '/g') === 'old'));
fs.mkdirSync(t + '/d');
copy('a file to an existing directory, no options', t + '/f', t + '/d');
copy('a file to an existing directory, force off', t + '/f', t + '/d', { force: false });
out('  the directory is still a directory: ' + directory(t + '/d'));
copy('a file to a path whose parent is absent', t + '/f', t + '/nope/deeper/g');
out('  the copy is there: ' + (text(t + '/nope/deeper/g') === 'old'));
copy('an absent file', t + '/absent', t + '/g');
copy('a file onto itself', t + '/f', t + '/f');
fs.utimesSync(t + '/f', 1000000000, 1000000000);
copy('a file with preserveTimestamps', t + '/f', t + '/stamped', { preserveTimestamps: true });
out('  the copy has the times: ' + mtimeKept(t + '/stamped', 1000000000));
copy('a file without them', t + '/f', t + '/unstamped');
out('  the copy has other times: ' + (mtimeKept(t + '/unstamped', 1000000000) === false));
fs.writeFileSync(t + '/there', 'x');
copy('a file with preserveTimestamps onto an existing one', t + '/f', t + '/there', { preserveTimestamps: true });
out('  the copy has the times: ' + mtimeKept(t + '/there', 1000000000));
copy('a file with COPYFILE_EXCL onto an existing path', t + '/f', t + '/g', { mode: fs.constants.COPYFILE_EXCL });
out('  the existing file was replaced: ' + (text(t + '/g') === 'old'));
copy('a file with mode 4', t + '/f', t + '/g', { mode: 4 });

// `copyFileSync` with a mode: the binding's own call
var copyFile = function (label, src, dest, mode) {
  try { fs.copyFileSync(src, dest, mode); out(label + ' => ok'); }
  catch (e) { out(label + ' => ' + report(e, src, dest)); }
};
// --- the mode of a copy: the clone bits, `COPYFILE_FICLONE` and
// `COPYFILE_FICLONE_FORCE`. What a filesystem makes of cloning is the
// filesystem's: compared here on the same one, never expected
t = tree();
fs.writeFileSync(t + '/f', 'the content', { mode: 0o640 });
var bits = [0, 1, 2, 3, 4, 5, 6, 7];
for (var b = 0; b < bits.length; b++) {
  var m = bits[b];
  copyFile('copyFileSync(f, copy' + m + ', ' + m + ')', t + '/f', t + '/copy' + m, m);
  out('  it holds the text: ' + (text(t + '/copy' + m) === 'the content') + ', with the mode: ' + (mode(t + '/copy' + m) === 0o640));
}
fs.writeFileSync(t + '/there', 'old');
copyFile('copyFileSync(f, an existing file, 4)', t + '/f', t + '/there', 4);
out('  the existing file: ' + (exists(t + '/there') ? (text(t + '/there') === 'the content' ? 'replaced' : 'kept') : 'gone'));
fs.writeFileSync(t + '/there', 'old');
copyFile('copyFileSync(f, an existing file, 2)', t + '/f', t + '/there', 2);
out('  the existing file: ' + (exists(t + '/there') ? (text(t + '/there') === 'the content' ? 'replaced' : 'kept') : 'gone'));
copyFile('copyFileSync(f, an existing file, 3)', t + '/f', t + '/there', 3);
out('  the existing file: ' + (text(t + '/there') === 'the content' ? 'replaced' : 'kept'));
fs.mkdirSync(t + '/adir');
copyFile('copyFileSync(f, a directory, 4)', t + '/f', t + '/adir', 4);
copyFile('copyFileSync(f, a directory, 2)', t + '/f', t + '/adir', 2);
copyFile('copyFileSync(f, absent/a, 4)', t + '/f', t + '/absent/a', 4);
copyFile('copyFileSync(absent, a, 4)', t + '/absent', t + '/a', 4);
fs.writeFileSync(t + '/file', 'x');
copyFile('copyFileSync(f, a file as the parent, 4)', t + '/f', t + '/file/inside', 4);
copy('cpSync(f, c2, {mode: 2})', t + '/f', t + '/c2', { mode: 2 });
out('  c2: ' + (exists(t + '/c2') ? (text(t + '/c2') === 'the content' && mode(t + '/c2') === 0o640 ? 'made' : 'made wrong') : 'nothing'));
copy('cpSync(f, c4, {mode: 4})', t + '/f', t + '/c4', { mode: 4 });
out('  c4: ' + (exists(t + '/c4') ? (text(t + '/c4') === 'the content' && mode(t + '/c4') === 0o640 ? 'made' : 'made wrong') : 'nothing'));
copy('cpSync(f, c4, {mode: 4, force: false})', t + '/f', t + '/c4', { mode: 4, force: false });
fs.writeFileSync(t + '/over', 'old');
copy('cpSync(f, over, {mode: 4}) (existing, force on)', t + '/f', t + '/over', { mode: 4 });
out('  over: ' + (exists(t + '/over') ? (text(t + '/over') === 'the content' ? 'replaced' : 'kept') : 'gone'));
fs.writeFileSync(t + '/over', 'old');
copy('cpSync(f, over, {mode: 4, force: false})', t + '/f', t + '/over', { mode: 4, force: false });
out('  over: ' + (text(t + '/over') === 'old' ? 'kept' : 'something else'));
copy('cpSync(f, over, {mode: 3}) (existing, force on)', t + '/f', t + '/over', { mode: 3 });
out('  over: ' + (text(t + '/over') === 'the content' ? 'replaced' : 'kept'));
fs.mkdirSync(t + '/d'); fs.writeFileSync(t + '/d/x', 'xx', { mode: 0o600 });
// node 18 answers ENOTSUP for a mode below a directory where node 24
// makes nothing of it; compared only where node lives through it
if (modernNode) {
  copy('cpSync(d, dc, {recursive: true, mode: 4})', t + '/d', t + '/dc', { recursive: true, mode: 4 });
  out('  dc/x: ' + (exists(t + '/dc/x') ? (mode(t + '/dc/x') === 0o600 ? 'made' : 'made wrong') : 'nothing'));
}
copy('cpSync(d, dfc, {recursive: true, mode: 4, filter: function () { return true; }})', t + '/d', t + '/dfc', { recursive: true, mode: 4, filter: function () { return true; } });
out('  dfc/x: ' + (exists(t + '/dfc/x') ? (mode(t + '/dfc/x') === 0o600 ? 'made' : 'made wrong') : 'nothing'));
out('the constants: ' + fs.constants.COPYFILE_FICLONE + ' ' + fs.constants.COPYFILE_FICLONE_FORCE);
// a link for a destination: the copy goes through it, as node's does —
// the file it points at is overwritten and takes the source's mode.
// A forced clone that fails empties the file and removes the link in
// node; this runtime leaves both as they stood (M33, the deliberate
// divergence) — the state after a failure is not compared, and a unit
// test pins this runtime's answer
var renewed = function () { fs.rmSync(t + '/linkdest', { force: true }); fs.writeFileSync(t + '/precious', 'THE TARGET', { mode: 0o600 }); fs.symlinkSync(t + '/precious', t + '/linkdest'); };
var quoted = function (x) { return "'" + x + "'"; };
var theLink = function () { return 'the link is ' + (link(t + '/linkdest') ? 'a link' : (exists(t + '/linkdest') ? 'a file' : 'gone')) + ', the file it pointed at holds ' + quoted(text(t + '/precious')) + ' with the mode ' + mode(t + '/precious'); };
renewed();
copyFile('copyFileSync(f, a link to another file, 0)', t + '/f', t + '/linkdest', 0);
out('  ' + theLink());
renewed();
copyFile('copyFileSync(f, a link to another file, 2)', t + '/f', t + '/linkdest', 2);
out('  ' + theLink());
renewed();
copyFile('copyFileSync(f, a link to another file, 4)', t + '/f', t + '/linkdest', 4);
// the after-state is the deliberate divergence (M33): not compared

// --- a directory
t = tree();
fs.mkdirSync(t + '/src'); fs.mkdirSync(t + '/src/sub', { mode: 0o750 });
fs.writeFileSync(t + '/src/a', 'a'); fs.writeFileSync(t + '/src/sub/b', 'b', { mode: 0o600 });
copy('a directory with recursive to a new path', t + '/src', t + '/dest', { recursive: true });
out('  the tree is there: ' + (text(t + '/dest/a') === 'a' && text(t + '/dest/sub/b') === 'b'));
out('  the directory has the mode: ' + (mode(t + '/dest') === mode(t + '/src')) + ', the one below: ' + (mode(t + '/dest/sub') === 0o750) + ', the file below: ' + (mode(t + '/dest/sub/b') === 0o600));
copy('a directory without recursive', t + '/src', t + '/plain');
copy('a directory without recursive, with force off', t + '/src', t + '/plain', { force: false });
fs.writeFileSync(t + '/dest/a', 'changed');
copy('a directory onto an existing one, no options', t + '/src', t + '/dest', { recursive: true });
out('  the file that differed was replaced: ' + (text(t + '/dest/a') === 'a'));
fs.writeFileSync(t + '/dest/a', 'changed');
copy('a directory onto an existing one, force off', t + '/src', t + '/dest', { recursive: true, force: false });
out('  the file that differed kept its text: ' + (text(t + '/dest/a') === 'changed'));
copy('a directory onto an existing one, force off and errorOnExist', t + '/src', t + '/dest', { recursive: true, force: false, errorOnExist: true });
out('  the file that differed kept its text: ' + (text(t + '/dest/a') === 'changed'));
copy('a directory onto an existing one, errorOnExist alone', t + '/src', t + '/dest', { recursive: true, errorOnExist: true });
out('  the file that differed was replaced: ' + (text(t + '/dest/a') === 'a'));
fs.writeFileSync(t + '/elsewhere', 'x');
copy('a directory onto an existing file', t + '/src', t + '/elsewhere', { recursive: true });
copy('a directory onto an existing file, with force off', t + '/src', t + '/elsewhere', { recursive: true, force: false });
out('  the file is still a file holding x: ' + (file(t + '/elsewhere') && text(t + '/elsewhere') === 'x'));
copy('a directory into its own subtree', t + '/src', t + '/src/inside', { recursive: true });
copy('a directory onto itself', t + '/src', t + '/src', { recursive: true });
copy('a directory to a path whose parents are absent', t + '/src', t + '/nope/deeper/dest', { recursive: true });
out('  the copy is there: ' + (text(t + '/nope/deeper/dest/a') === 'a'));
fs.mkdirSync(t + '/empty');
copy('an empty directory', t + '/empty', t + '/empty-copy', { recursive: true });
out('  the copy is a directory: ' + directory(t + '/empty-copy'));
fs.utimesSync(t + '/src', 1000000000, 1000000000); fs.utimesSync(t + '/src/a', 2000000000, 2000000000);
// node 24 keeps a directory's own timestamps with
// preserveTimestamps, node 18 does not; compared where node does
if (modernNode) {
  copy('a directory with preserveTimestamps', t + '/src', t + '/stamped', { recursive: true, preserveTimestamps: true });
  out('  the file below has the times: ' + mtimeKept(t + '/stamped/a', 2000000000) + ', the directory itself: ' + mtimeKept(t + '/stamped', 1000000000));
}
if (modernNode) {
  copy('a directory with preserveTimestamps and a filter', t + '/src', t + '/stamped2', { recursive: true, preserveTimestamps: true, filter: function () { return true; } });
  out('  the file below has the times: ' + mtimeKept(t + '/stamped2/a', 2000000000) + ', the directory itself: ' + mtimeKept(t + '/stamped2', 1000000000));
}
copy('a directory without them', t + '/src', t + '/unstamped', { recursive: true });
out('  the file below has other times: ' + (mtimeKept(t + '/unstamped/a', 2000000000) === false));

// --- links
t = tree();
fs.mkdirSync(t + '/one'); fs.mkdirSync(t + '/two');
fs.writeFileSync(t + '/one/f', 'linked');
fs.symlinkSync('../one/f', t + '/two/relative');
fs.symlinkSync(t + '/one/f', t + '/two/absolute');
fs.symlinkSync('../one', t + '/two/to-dir');
copy('a link with a relative target, no options', t + '/two/relative', t + '/copy');
out('  the copy is a link: ' + link(t + '/copy') + ', pointing ' + pointsTo(t + '/copy', t + '/one/f'));
copy('the same with verbatimSymlinks', t + '/two/relative', t + '/verbatim', { verbatimSymlinks: true });
out('  the copy is a link: ' + link(t + '/verbatim') + ', pointing ' + pointsTo(t + '/verbatim', '../one/f'));
copy('a link with an absolute target', t + '/two/absolute', t + '/copy2');
out('  the copy is a link: ' + link(t + '/copy2') + ', pointing ' + pointsTo(t + '/copy2', t + '/one/f'));
// a link to a directory as the source: node 22 reworked cpSync's
// symlink handling; compared only where node answers the reworked way
if (modernNode) {
  copy('a link to a directory, without recursive', t + '/two/to-dir', t + '/dir-link');
  copy('a link to a directory, with recursive', t + '/two/to-dir', t + '/dir-link', { recursive: true });
  out('  the copy is a link: ' + link(t + '/dir-link') + ', pointing ' + pointsTo(t + '/dir-link', t + '/one'));
}
if (modernNode) {
  copy('a link to a file, with dereference alone', t + '/two/relative', t + '/followed', { dereference: true });
  copy('a link to a file, with dereference and recursive', t + '/two/relative', t + '/followed', { dereference: true, recursive: true });
  out('  the copy is a file holding the text: ' + (file(t + '/followed') && text(t + '/followed') === 'linked'));
}
if (modernNode) { copy('a link to a directory, with dereference alone', t + '/two/to-dir', t + '/followed-dir', { dereference: true }); }
if (modernNode) { copy('a link to a directory, with dereference and recursive', t + '/two/to-dir', t + '/followed-tree', { dereference: true, recursive: true }); }
out('  the copy is a directory holding f: ' + (file(t + '/followed-tree/f') && text(t + '/followed-tree/f') === 'linked'));
fs.symlinkSync(t + '/one/f', t + '/existing');
copy('a link onto a link with the same target, no options', t + '/two/absolute', t + '/existing');
if (modernNode) { copy('a link onto a link with another target, no options', t + '/two/to-dir', t + '/existing'); }
out('  the existing link now points ' + pointsTo(t + '/existing', t + '/one'));
fs.symlinkSync('./one/f', t + '/other-link');
copy('a link onto a relative link to the same file, no options', t + '/two/absolute', t + '/other-link');
out('  the existing link still points ' + pointsTo(t + '/other-link', './one/f'));
fs.symlinkSync('../nowhere', t + '/to-nowhere');
copy('a link onto a link that points nowhere', t + '/two/absolute', t + '/to-nowhere');
out('  the existing link still points ' + pointsTo(t + '/to-nowhere', '../nowhere'));
fs.writeFileSync(t + '/plain', 'x');
copy('a link onto an existing file, no options', t + '/two/relative', t + '/plain');
out('  the file is still a file: ' + file(t + '/plain'));
copy('a link onto an existing file, with force', t + '/two/relative', t + '/plain', { force: true });
out('  the file is still a file: ' + file(t + '/plain'));
fs.mkdirSync(t + '/adir');
copy('a link onto an existing directory, with force', t + '/two/relative', t + '/adir', { force: true });
out('  the directory is still a directory: ' + directory(t + '/adir'));
fs.symlinkSync(t + '/nowhere', t + '/dangling');
if (modernNode) { copy('a link that points nowhere, no options', t + '/dangling', t + '/dangling-copy', { recursive: true }); }
copy('a link that points nowhere, with dereference and recursive', t + '/dangling', t + '/dangling-followed', { dereference: true, recursive: true });
out('  nothing was made: ' + (exists(t + '/dangling-copy') === false && exists(t + '/dangling-followed') === false));
// a tree with links in it
fs.symlinkSync('../one/f', t + '/two/in-tree');
copy('a directory with links, recursive', t + '/two', t + '/two-copy', { recursive: true });
out('  the links were copied as links: ' + (link(t + '/two-copy/relative') && link(t + '/two-copy/in-tree')) + ', the relative one pointing ' + pointsTo(t + '/two-copy/relative', t + '/one/f'));
copy('a directory with links, recursive and verbatimSymlinks', t + '/two', t + '/two-verbatim', { recursive: true, verbatimSymlinks: true });
out('  the relative one pointing ' + pointsTo(t + '/two-verbatim/relative', '../one/f'));
// node 22 reworked cpSync's dereference of a link inside a tree;
// compared only where node answers the reworked way
if (modernNode) {
  copy('a directory with links, recursive and dereference', t + '/two', t + '/two-followed', { recursive: true, dereference: true });
  out('  the link is still a link: ' + link(t + '/two-followed/relative'));
}
copy('a directory with links, recursive, dereference and a filter', t + '/two', t + '/two-followed2', { recursive: true, dereference: true, filter: function () { return true; } });
out('  the link became a file holding the text: ' + (file(t + '/two-followed2/relative') && text(t + '/two-followed2/relative') === 'linked'));

// --- the filter
t = tree();
fs.mkdirSync(t + '/src'); fs.mkdirSync(t + '/src/keep'); fs.mkdirSync(t + '/src/skip');
fs.writeFileSync(t + '/src/a', 'a'); fs.writeFileSync(t + '/src/b', 'b');
fs.writeFileSync(t + '/src/keep/c', 'c'); fs.writeFileSync(t + '/src/skip/d', 'd');
var no = function () { return false; };
var yes = function () { return true; };
var notB = function (src, dest) { return dest !== t + '/dest/b'; };
var notSkip = function (src) { return src !== t + '/src/skip'; };
var saw;
var recording = function (src, dest) { saw = saw + ' ' + (src === t + '/src/a' ? 'the source' : 'something else') + '>' + (dest === t + '/g5' ? 'the destination' : 'something else'); return true; };
copy('a file with a filter that refuses', t + '/src/a', t + '/g', { filter: no });
out('  nothing was copied: ' + (exists(t + '/g') === false));
copy('a file with a filter that allows', t + '/src/a', t + '/g', { filter: yes });
out('  the file was copied: ' + (text(t + '/g') === 'a'));
copy('a file with a filter answering 1', t + '/src/a', t + '/g2', { filter: function () { return 1; } });
out('  the file was copied: ' + (exists(t + '/g2')));
copy('a file with a filter answering a text', t + '/src/a', t + '/g3', { filter: function () { return 'no'; } });
out('  the file was copied: ' + (exists(t + '/g3')));
copy('a file with a filter answering undefined', t + '/src/a', t + '/g4', { filter: function () {} });
out('  the file was copied: ' + (exists(t + '/g4')));
saw = '';
copy('a file with a filter that looks at its arguments', t + '/src/a', t + '/g5', { filter: recording });
out('  the filter saw:' + saw);
copy('a directory with a filter that refuses one file', t + '/src', t + '/dest', { recursive: true, filter: notB });
out('  a is there: ' + (text(t + '/dest/a') === 'a') + ', b is not: ' + (exists(t + '/dest/b') === false) + ', keep/c is: ' + (text(t + '/dest/keep/c') === 'c') + ', and skip/d is: ' + (text(t + '/dest/skip/d') === 'd'));
copy('a directory with a filter that refuses a directory', t + '/src', t + '/dest2', { recursive: true, filter: notSkip });
out('  skip is not there: ' + (exists(t + '/dest2/skip') === false) + ', a is: ' + (text(t + '/dest2/a') === 'a'));
copy('a directory with a filter that refuses it', t + '/src', t + '/refused', { recursive: true, filter: no });
out('  nothing was made: ' + (exists(t + '/refused') === false));
copy('a file with a filter that throws', t + '/src/a', t + '/g6', { filter: function () { throw new Error('refused by the filter'); } });
out('  nothing was copied: ' + (exists(t + '/g6') === false));
try { fs.cpSync(t + '/src/a', t + '/g6b', { filter: function () { throw 42; } }); out('a filter throwing a number => ok'); }
catch (e) { out('a filter throwing a number => threw ' + e); }
out('  nothing was copied: ' + (exists(t + '/g6b') === false));
copy('a file with a filter that is not a function', t + '/src/a', t + '/g7', { filter: 1 });
copy('a file with a filter that is a string', t + '/src/a', t + '/g7', { filter: 'x' });
copy('a file with a filter that is null', t + '/src/a', t + '/g7', { filter: null });
copy('a file with a filter that is undefined', t + '/src/a', t + '/g7', { filter: undefined });
out('  g7 is there: ' + exists(t + '/g7'));
var asked = 0;
copy('a directory with a filter that counts', t + '/src', t + '/counted', { recursive: true, filter: function () { asked = asked + 1; return true; } });
out('  it was asked once for the directory and once for each of the five below: ' + (asked === 6));
copy('an absent source with a filter that refuses', t + '/absent', t + '/g8', { filter: no });
out('  nothing was made: ' + (exists(t + '/g8') === false) + ' (the filter ran before the source was looked at)');

// --- the options themselves
t = tree();
fs.writeFileSync(t + '/f', 'x');
copy('with dereference and verbatimSymlinks', t + '/f', t + '/g', { dereference: true, verbatimSymlinks: true });
copy('with no options at all', t + '/f', t + '/g');
copy('with an empty object', t + '/f', t + '/g', {});
copy('with recursive undefined', t + '/f', t + '/g', { recursive: undefined });
copy('with force null', t + '/f', t + '/g', { force: null });
copy('with a number', t + '/f', t + '/g', 1);
copy('with a string', t + '/f', t + '/g', 'x');
copy('with null', t + '/f', t + '/g', null);
copy('with an array', t + '/f', t + '/g', []);
copy('with preserveTimestamps yes', t + '/f', t + '/g', { preserveTimestamps: 'yes' });
copy('with mode true', t + '/f', t + '/g', { mode: true });
copy('with mode 8', t + '/f', t + '/g', { mode: 8 });
copy('with mode 1.5', t + '/f', t + '/g', { mode: 1.5 });
copy('with mode null', t + '/f', t + '/g', { mode: null });
copy('with mode undefined', t + '/f', t + '/g', { mode: undefined });
copy('with filter undefined and force false', t + '/f', t + '/g', { filter: undefined, force: false });
copy('with unknown properties', t + '/f', t + '/g', { unknown: 1, another: 'x' });
copy('with a function as the options', t + '/f', t + '/g', function () {});
out('  the source is a file: ' + file(t + '/f') + ', the copy is there: ' + (text(t + '/g') === 'x'));
