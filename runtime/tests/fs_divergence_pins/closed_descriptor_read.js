// The read of a closed descriptor: the most up-to-date node (24.22.3,
// measured twice on CI) aborts on its own assertion here — the abort
// class, and the spec this pin pins. Node 18 answered instead, with an
// internal corruption: the closed number then aliased the process's
// stdin at the kernel level (fstat of it answered the tty's own stat),
// and the '' it answered was stdin at EOF. That answer is the outdated
// behavior, not the spec, and this pin does not compare with it
// (requires-node-24+). On the spec's node the pin watches the abort
// happen and holds the one thing that must hold everywhere: this
// runtime does not crash — it answers, in its defined way
fs.writeFileSync(root + '/f', 'THE TEXT');
var fd = fs.openSync(root + '/f', 'r');
fs.closeSync(fd);
try { out('first ' + JSON.stringify(fs.readFileSync(fd, 'utf8'))); }
catch (e) { out('first ' + e.code + ' ' + JSON.stringify(e.message)); }
try { out('second ' + JSON.stringify(fs.readFileSync(fd, 'utf8'))); }
catch (e) { out('second ' + e.code); }
try { out('fstat ' + fs.fstatSync(fd).size); }
catch (e) { out('fstat ' + e.code); }
