// A failed forced clone onto a link destination: Node removes the link
// and empties the file it pointed at — the mirroring law carries the
// destruction exactly (the pin that guards M33's revert). The syscall
// name drifts across node builds (copyfile on 18, cp on 24), so the
// pin carries the errno only; the unit test pins the local shape whole
fs.writeFileSync(root + '/src', 'THE SOURCE');
fs.writeFileSync(root + '/target', 'THE TARGET');
fs.symlinkSync(root + '/target', root + '/linkdest');
try {
  fs.copyFileSync(root + '/src', root + '/linkdest', 4);
  out('no-throw');
} catch (e) {
  out('threw ' + e.code + ' ' + e.errno);
}
out('dest ' + (fs.existsSync(root + '/linkdest')
  ? (fs.lstatSync(root + '/linkdest').isSymbolicLink() ? 'link' : 'file')
  : 'gone'));
out('target ' + (fs.existsSync(root + '/target') ? JSON.stringify(fs.readFileSync(root + '/target').toString()) : 'gone'));
