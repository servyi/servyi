// The error objects, field by field: the kernel's, the descriptor's,
// the type's, the value's, the range's.
fs.writeFileSync(root + '/f', 'x');
try { fs.readFileSync(root + '/absent'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/absent')); }
// reading a directory: the read's own syscall, no path
try { fs.readFileSync(root); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === undefined)); }
// (a wrongly shaped path is not printed: node 18 and node 20 answer
// it differently — a crash against a type error — and the suite stays
// version-stable; the unit tests carry the type error's shape)
// a null byte: refused before any syscall (the message's Received
// tail carries the raw NUL, which this engine's strings do not hold —
// the unit tests carry the message; the code is the comparable part)
try { fs.readFileSync('/tmp/a\0b'); out('no-throw'); }
catch (e) { out(e.code); }
// a uid out of the kernel's range
try { fs.chownSync(root + '/f', -5, 0); out('no-throw'); }
catch (e) { out(e.code + (modernNode ? ' ' + e.message : '')); }
// an encoding that is not one, on the options object (message: as
// above, the code is the version-stable part)
try { fs.readFileSync(root + '/f', {encoding: 42}); out('no-throw'); }
catch (e) { out(e.code); }
// an empty path: what every Node answers the same. Node 18 left the
// path off the error and out of the message; node 20+ report it, as this
// runtime does — the unit tests carry that answer, which differs by
// version here.
try { fs.readFileSync(''); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall); }
// a value error carries no syscall, no errno and no path: its code and its message
try { fs.chownSync(root + '/f', -5, 0); out('no-throw'); }
catch (e) { out(e.code + ' ' + (e.errno === undefined) + ' ' + (e.syscall === undefined) + ' ' + (e.path === undefined)); }
// a type error likewise (its message is the subset's own: no Buffer here).
// A wrongly shaped path is left to the unit tests: node 18 and node 20
// answer it differently, as the case above says.
try { fs.writeFileSync(root + '/f'); out('no-throw'); }
catch (e) { out(e.code + ' ' + (e.errno === undefined) + ' ' + (e.syscall === undefined) + ' ' + (e.path === undefined)); }
// a bad descriptor: the syscall on the error, and not in the message
try { fs.closeSync(99); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === undefined) + ' ' + e.message); }
try { fs.writeSync(99, 'a'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === undefined) + ' ' + e.message); }
// a directory read names the read, and carries no path
try { fs.readFileSync(root); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === undefined) + ' ' + e.message); }
