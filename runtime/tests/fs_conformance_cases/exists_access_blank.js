// exists never throws; access answers the kernel; the blank
// constructors answer Node's blanks; the times a utimes sets.
fs.writeFileSync(root + '/f', 'x');
out(fs.existsSync(root + '/f'));
out(fs.existsSync(root + '/absent'));
fs.accessSync(root + '/f');
try { fs.accessSync(root + '/absent'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/absent')); }
// (the blank constructors are an engine-level edge — node's blank
// needs `new`, this engine's natives take plain calls — and stay in
// the unit tests, not here)
// utimes, observed as facts
fs.utimesSync(root + '/f', 12345, 54321);
out(fs.statSync(root + '/f').atimeMs);
out(fs.statSync(root + '/f').mtimeMs);
// chown to the file's own ids answers nothing
var me = fs.statSync(root + '/f');
out(fs.chownSync(root + '/f', me.uid, me.gid));
// mkdtemp: the tail's length (the random middle is never printed),
// and the directory it made
var made = fs.mkdtempSync(root + '/pre-');
out(made.length - (root + '/pre-').length);
out(fs.existsSync(made));
