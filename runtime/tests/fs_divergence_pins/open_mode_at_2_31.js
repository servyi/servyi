// openSync with a mode at 2^31: Node aborts the process (its C++
// asserts IsInt32 — measured on node 18 and 24.22.3). This runtime
// never aborts: it takes the mode for the whole u32 it names (kept —
// the abort class). Node crashes and the pin compares nothing
fs.writeFileSync(root + '/f', 'x');
var fd = fs.openSync(root + '/f', 'w', 2147483648);
fs.writeSync(fd, 'taken');
fs.closeSync(fd);
out('mode taken: ' + fs.readFileSync(root + '/f', 'utf8'));
