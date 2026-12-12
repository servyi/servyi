// The Stats of a file: its size, its type tests, its mode after a
// chmod (both sides share one umask), the link count a hard link
// makes.
fs.writeFileSync(root + '/f', '12345');
var s = fs.statSync(root + '/f');
out(s.size);
out(s.isFile());
out(s.isDirectory());
out(s.blocks > 0);
out(s.blksize > 0);
fs.chmodSync(root + '/f', 0o640);
out((fs.statSync(root + '/f').mode & 0o777));
fs.linkSync(root + '/f', root + '/f2');
out(fs.statSync(root + '/f2').nlink);
// the mode rides a copy; the directory's mode rides a recursive cp
fs.mkdirSync(root + '/d', {mode: 0o750});
out((fs.statSync(root + '/d').mode & 0o777));
