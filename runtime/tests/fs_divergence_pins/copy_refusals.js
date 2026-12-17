// The copy refusals: Node's own errno (un-negated), syscall and path
// on each — now carried (fixed; the pin guards the shape). Two links
// onto the same target and a link into its own subtree refuse as
// Node refuses them (fixed, M35: the codes were crossed before)
fs.mkdirSync(root + '/src', { recursive: true });
fs.writeFileSync(root + '/src/a', 'x');
fs.mkdirSync(root + '/d/inner', { recursive: true });
fs.writeFileSync(root + '/f', 'y');
fs.symlinkSync(root + '/f', root + '/lf');
fs.symlinkSync(root + '/f', root + '/lf2');
fs.symlinkSync(root + '/d', root + '/ld');
fs.symlinkSync(root + '/d/inner', root + '/linner');
fs.symlinkSync(root + '/d', root + '/ld2');
function trycp(name, a, b, opts) {
  try { fs.cpSync(a, b, opts); out(name + ' no-throw'); }
  catch (e) { out(name + ' ' + e.code + (nodeReportsCopyErrno ? ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === b) : '')); }
}
trycp('file->its-dir', root + '/src/a', root + '/src');
trycp('dir no-recursive', root + '/src', root + '/plain');
trycp('same-target dir links', root + '/ld2', root + '/ld', { recursive: true });
trycp('same-target file links', root + '/lf', root + '/lf2');
trycp('dir-link onto inner-link', root + '/ld', root + '/linner', { recursive: true });
