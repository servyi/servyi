// Every encoding the subset carries, on one fixed run of bytes.
fs.writeFileSync(root + '/b.bin', dataOf([0x35, 0xf7, 0xff, 0x00, 0x41]));
var read = function (encoding) { return fs.readFileSync(root + '/b.bin', encoding); };
out(read('utf8'));
out(read('UTF8'));
out(read('utf-8'));
out(read('latin1'));
out(read('binary'));
out(read('ascii'));
out(read('hex'));
out(read('HEX'));
out(read('base64'));
// no encoding at all: the bytes
out(fs.readFileSync(root + '/b.bin').length);
// an empty encoding is no encoding
out(fs.readFileSync(root + '/b.bin', {encoding: ''}).length);
// an unknown name is refused (the message's wording changed between
// node 18 and 20 — the code is the version-stable part; the unit
// tests carry the message this runtime answers)
try { fs.readFileSync(root + '/b.bin', 'bogus'); out('no-throw'); }
catch (e) { out(e.code); }
