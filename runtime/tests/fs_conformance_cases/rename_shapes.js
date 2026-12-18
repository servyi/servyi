// rename moves; a missing source answers with both paths.
fs.writeFileSync(root + '/before', 'moved');
fs.renameSync(root + '/before', root + '/after');
out(fs.readFileSync(root + '/after', 'utf8'));
out(fs.existsSync(root + '/before'));
try { fs.renameSync(root + '/no-a', root + '/no-b'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/no-a') + ' ' + (e.dest === root + '/no-b')); }
