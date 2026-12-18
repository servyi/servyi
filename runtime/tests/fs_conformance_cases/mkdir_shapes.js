// mkdir: the first level a recursive call answers, the refusal over
// an existing directory, the mode option.
fs.mkdirSync(root + '/a');
var made = fs.mkdirSync(root + '/a/b/c', {recursive: true});
out(made === root + '/a/b');
out(fs.mkdirSync(root + '/a/b/c', {recursive: true}) === undefined);
try { fs.mkdirSync(root + '/a'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/a')); }
fs.mkdirSync(root + '/m', {mode: 0o711});
out(fs.statSync(root + '/m').mode & 0o777);
