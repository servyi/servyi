// The descriptor family: open flags, positioned writes, reads with
// and without a position, the end of the file, the closed answer.
fs.writeFileSync(root + '/d.bin', '0123456789');
// 'a' writes at the end
var fd = fs.openSync(root + '/d.bin', 'a');
out(fs.writeSync(fd, 'AB'));
fs.closeSync(fd);
out(fs.readFileSync(root + '/d.bin', 'utf8'));
// 'r+' writes in place
fd = fs.openSync(root + '/d.bin', 'r+');
out(fs.writeSync(fd, 'XY', 2));
fs.closeSync(fd);
out(fs.readFileSync(root + '/d.bin', 'utf8'));
// the numeric bits create and truncate
fs.writeFileSync(root + '/bits', 'to be replaced');
fd = fs.openSync(root + '/bits', fs.constants.O_WRONLY | fs.constants.O_TRUNC);
fs.writeSync(fd, 'bits');
fs.closeSync(fd);
out(fs.readFileSync(root + '/bits', 'utf8'));
// a read with a position, and one to the end
fd = fs.openSync(root + '/d.bin', 'r');
out(readSome(fd, 4, 1).join(','));
out(readSome(fd, 100).length);
fs.closeSync(fd);
// a write over a byte array, its count
fs.writeFileSync(root + '/arr', '');
fd = fs.openSync(root + '/arr', 'w');
out(writeSome(fd, [104, 105]));
fs.closeSync(fd);
out(fs.readFileSync(root + '/arr', 'utf8'));
// a closed descriptor names its own syscall, no path
try { fs.writeSync(fd, 'x'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === undefined)); }
// the modes and lengths over a descriptor
fd = fs.openSync(root + '/mode', 'w', 0o640);
fs.writeSync(fd, '12345');
fs.fchmodSync(fd, 0o604);
fs.closeSync(fd);
out(fs.statSync(root + '/mode').mode & 0o777);
fd = fs.openSync(root + '/mode', 'r+');
fs.ftruncateSync(fd, 2);
out(fs.fstatSync(fd).size);
out(fs.fsyncSync(fd));
out(fs.fdatasyncSync(fd));
fs.closeSync(fd);
out(fs.readFileSync(root + '/mode', 'utf8'));
// 'wx' refuses an existing path
try { fs.openSync(root + '/mode', 'wx'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall); }
