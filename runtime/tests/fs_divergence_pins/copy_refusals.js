// The copy refusals: Node's own errno (un-negated), syscall and path
// on each — now carried (fixed; the pin guards the shape), and two
// links onto the same target refuse as Node refuses them (fixed, M36:
// the codes were crossed before). A link onto a link into its own
// subtree is deliberately absent: node 18 answers ERR_FS_CP_EINVAL
// there and node 24's C++ checks ERR_FS_CP_DIR_TO_NON_DIR — the pin
// carries only what the generations agree on
fs.mkdirSync(root + '/src', { recursive: true });
fs.writeFileSync(root + '/src/a', 'x');
fs.mkdirSync(root + '/d/inner', { recursive: true });
fs.writeFileSync(root + '/f', 'y');
fs.symlinkSync(root + '/f', root + '/lf');
fs.symlinkSync(root + '/f', root + '/lf2');
fs.symlinkSync(root + '/d', root + '/ld');
fs.symlinkSync(root + '/d', root + '/ld2');
fs.linkSync(root + '/f', root + '/fhard');
function trycp(name, a, b, opts) {
  try { fs.cpSync(a, b, opts); out(name + ' no-throw'); }
  catch (e) { out(name + ' ' + e.code + (nodeReportsCopyErrno ? ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === b) : '')); }
}
trycp('file->its-dir', root + '/src/a', root + '/src');
trycp('dir no-recursive', root + '/src', root + '/plain');
trycp('same-target dir links', root + '/ld2', root + '/ld', { recursive: true });
trycp('same-target file links', root + '/lf', root + '/lf2');
// the same file twice over by its inode — a hardlink of the source
// refuses, a link does not (M36: the refusal is inode identity, both
// generations agree on the code)
trycp('hardlink of the source', root + '/f', root + '/fhard');
