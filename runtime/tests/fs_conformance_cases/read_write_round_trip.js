// The read/write core, both data shapes.
fs.writeFileSync(root + '/a.txt', 'hello');
out(fs.readFileSync(root + '/a.txt', 'utf8'));
out(fs.readFileSync(root + '/a.txt').length);
out(fs.readFileSync(root + '/a.txt')[0]);
// a byte-array write reads back the same
fs.writeFileSync(root + '/b.bin', dataOf([104, 101, 108, 108, 111]));
out(fs.readFileSync(root + '/b.bin', 'utf8'));
// append grows, truncate shortens
fs.appendFileSync(root + '/a.txt', ' there');
out(fs.readFileSync(root + '/a.txt', 'utf8'));
fs.truncateSync(root + '/a.txt', 5);
out(fs.readFileSync(root + '/a.txt', 'utf8'));
// a byte-array append
fs.appendFileSync(root + '/b.bin', dataOf([33]));
out(fs.readFileSync(root + '/b.bin', 'utf8'));
