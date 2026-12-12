// Links: making one, reading it, resolving it, and lstat seeing what
// stat sees through.
fs.writeFileSync(root + '/target', 'x');
fs.symlinkSync(root + '/target', root + '/alias');
out(fs.readlinkSync(root + '/alias') === root + '/target');
out(fs.realpathSync(root + '/alias') === root + '/target');
out(fs.lstatSync(root + '/alias').isSymbolicLink());
out(fs.lstatSync(root + '/alias').isFile() === false);
out(fs.statSync(root + '/alias').isFile());
// the missing paths answer their own syscalls
try { fs.realpathSync(root + '/absent'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/absent')); }
try { fs.readlinkSync(root + '/absent'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall); }
// a hard link onto an existing name: both paths ride the error
fs.linkSync(root + '/target', root + '/second');
try { fs.linkSync(root + '/target', root + '/second'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/target') + ' ' + (e.dest === root + '/second')); }
