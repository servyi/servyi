// A string is put in its encoding before it is written, as Node puts
// it — leniently: hex stops at the first character that is no digit of
// it, base64 skips what is not a digit of it and stops at its padding.
// The bytes are read back plain. The two-byte encodings are not
// printed: Node writes them, and this runtime refuses them as it
// refuses them on a read (the design's recorded edge). An array of
// bytes is not printed either: Node takes none, this runtime writes it
// as it is (the unit tests carry that).
var wrote = function (data, encoding) {
  fs.writeFileSync(root + '/w', data, encoding);
  return fs.readFileSync(root + '/w').join(',');
};
out(wrote('hi'));
out(wrote('hi', 'utf8'));
out(wrote('a\u00e9', 'utf8'));
out(wrote('a\u00e9\u20ac', 'latin1'));
out(wrote('a\u00e9\u20ac', 'binary'));
out(wrote('a\u00e9\u20ac', 'ascii'));
out(wrote('a\u00e9\u20ac', 'LATIN1'));
out(wrote('Nff/AEE=', 'base64'));
out(wrote('Nff/AEE', 'base64'));
out(wrote('Nff/AEE=x', 'base64'));
out(wrote('N ff/AE E=', 'base64'));
out(wrote('N!ff/AEE=', 'base64'));
out(wrote('Nff/AEEx', 'base64'));
out(wrote('Nff/AEE\n=', 'base64'));
out(wrote('zh7/AA==', 'base64'));
out(wrote('-_-_', 'base64'));
out(wrote('Nff/AEE', 'base64url'));
out(wrote('35f7ff0041', 'hex'));
out(wrote('35F7FF0041', 'hex'));
out(wrote('35f7ff004', 'hex'));
out(wrote('35f7zz0041', 'hex'));
out(wrote('', 'hex'));
out(wrote('35 f7', 'hex'));
out(wrote('35f7', {encoding: 'hex'}));
out(wrote('hi', {encoding: ''}));
// an encoding that is not one: the code only — node 18 and node 20+
// word its message differently
try { wrote('hi', 'bogus'); out('no-throw'); }
catch (e) { out(e.code + ' ' + (e.errno === undefined) + ' ' + (e.syscall === undefined)); }
try { wrote('35f7', {encoding: 42}); out('no-throw'); }
catch (e) { out(e.code); }
// a string third argument is an encoding, never a flag
try { wrote('x', 'wx'); out('no-throw'); }
catch (e) { out(e.code); }
// an append encodes the same way
fs.writeFileSync(root + '/w2', '4142', 'hex');
fs.appendFileSync(root + '/w2', '4344', 'hex');
out(fs.readFileSync(root + '/w2').join(','));
// over a descriptor the encoding is the fourth argument, after the
// position; a string in the position's place names no position
var fd = fs.openSync(root + '/w3', 'w');
out(fs.writeSync(fd, '4142', undefined, 'hex'));
out(fs.writeSync(fd, '4344', null, 'hex'));
fs.closeSync(fd);
out(fs.readFileSync(root + '/w3').join(','));
var fd = fs.openSync(root + '/w4', 'w');
out(fs.writeSync(fd, '4142', 'hex'));
fs.closeSync(fd);
out(fs.readFileSync(root + '/w4').join(','));
