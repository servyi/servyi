// rm: a file, a tree, the refusal over a full one, and force.
fs.writeFileSync(root + '/f', 'x');
fs.rmSync(root + '/f');
out(fs.existsSync(root + '/f'));
fs.mkdirSync(root + '/tree/inner', {recursive: true});
fs.writeFileSync(root + '/tree/leaf', 'x');
fs.writeFileSync(root + '/tree/inner/deep', 'x');
fs.rmSync(root + '/tree', {recursive: true});
out(fs.existsSync(root + '/tree'));
// a full tree without recursive: Node's own code, the tree intact
// (the errno is Node's own numbering and is not printed)
fs.mkdirSync(root + '/full');
fs.writeFileSync(root + '/full/keep', 'x');
try { fs.rmSync(root + '/full'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.syscall); }
out(fs.existsSync(root + '/full/keep'));
// force ignores what is not there
out(fs.rmSync(root + '/gone', {force: true}));
// rmdir of the now-empty directory
fs.rmSync(root + '/full/keep');
fs.rmdirSync(root + '/full');
out(fs.existsSync(root + '/full'));
