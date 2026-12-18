// copyFile: the plain copy, and EXCL's refusal with both paths.
fs.writeFileSync(root + '/one', 'one');
fs.writeFileSync(root + '/two', 'two');
fs.copyFileSync(root + '/one', root + '/two');
out(fs.readFileSync(root + '/two', 'utf8'));
try { fs.copyFileSync(root + '/one', root + '/two', fs.constants.COPYFILE_EXCL); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/one') + ' ' + (e.dest === root + '/two')); }
// cp: a tree with a link in it, the directory's mode carried, the
// link kept as a link, a file's mode kept
fs.mkdirSync(root + '/src');
fs.writeFileSync(root + '/src/f', 'x');
fs.symlinkSync(root + '/src/f', root + '/src/when');
fs.chmodSync(root + '/src', 0o700);
fs.cpSync(root + '/src', root + '/dst', {recursive: true});
out(fs.lstatSync(root + '/dst/when').isSymbolicLink());
out(fs.readFileSync(root + '/dst/when', 'utf8'));
out(fs.statSync(root + '/dst').mode & 0o777);
out(fs.statSync(root + '/dst/f').mode & 0o777 === fs.statSync(root + '/src/f').mode & 0o777);
// a directory without recursive: Node's own code (the errno, the
// syscall and the path it carries differ between node 18 and 22 —
// the code is the version-stable part)
try { fs.cpSync(root + '/src', root + '/plain'); out('no-throw'); }
catch (e) { out(e.code); }
