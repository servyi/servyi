// Node's encodings by name: which spellings it takes, and what each
// makes of one string written and of one run of bytes read. Measured
// against node 24. A string is shown by its UTF-16 units, written to a
// file and read back as hex — the same road in both engines, and the
// only one that shows an unpaired surrogate.
var report = function (e) {
  var said = e.code + ' | errno=' + e.errno + ' | syscall=' + e.syscall;
  // a message's wording is node-20+'s; before that, code only
  return e.errno === undefined && e.syscall === undefined && modernNode ? said + ' | ' + e.message : said;
};
var fact = function (label, action) {
  try { out(label + ' => ok ' + show(action())); }
  catch (e) { out(label + ' => ' + report(e)); }
};
var unitsOf = function (text) {
  fs.writeFileSync(root + '/units', text, 'utf16le');
  return fs.readFileSync(root + '/units', 'hex');
};
var show = function (answer) {
  if (typeof answer === 'string') return 'text ' + unitsOf(answer);
  if (answer !== null && typeof answer === 'object' && typeof answer.length === 'number') {
    var text = 'bytes(' + answer.length + ')';
    for (var i = 0; i < answer.length; i++) text += ' ' + answer[i];
    return text;
  }
  return '' + answer;
};

// one string: a character of one byte, two and three, a pair of
// surrogates, and a plain letter after them. (An unpaired surrogate is
// not written as a literal here: this engine reads `'\ud800z'` as
// seven characters, not three — TriedAngle/KetteVM#119; the string
// below is made from bytes instead, which both engines read the same.)
var text = 'a\u00e9\u20ac\ud83d\ude00z';
var names = ['utf8', 'utf-8', 'UTF-8', 'Utf8', 'unicode-1-1-utf-8', 'latin1', 'binary', 'iso-8859-1', 'ascii', 'asciI', 'base64', 'BASE64', 'base64url', 'BASE64URL', 'hex', 'HEX', 'ucs2', 'ucs-2', 'UCS2', 'utf16le', 'utf-16le', 'utf16be', 'utf-16be', 'ucs-2-le', 'utf32le', 'utf-32le', '', 'utf', 'buffer', 'Buffer', 'BUFFER', 'json', 'raw', ' latin1', 'latin1 '];
// how base64 treats a character that is no digit changed between
// node builds: 24.22.3 and node 18 read a text's low bytes (a
// surrogate pair's high byte is `=`, which ends the digits), newer
// builds skip every character that is no digit — and this engine
// follows the skipping shape. The runner's image pool mixes both
// builds (measured 2026-12-16, mid-rollout), so the node's version
// cannot say which one is running: the runner asks the node binary
// itself — one write, a byte or nothing — and injects the answer into
// both engines, keeping the gate symmetric. The lines compare on a
// node that skips, are skipped on one that stops; the hex family is
// the leading run of digits on every build, and compares everywhere
for (var i = 0; i < names.length; i++) {
  var name = names[i];
  var base64Family = name === 'base64' || name === 'BASE64' || name === 'base64url' || name === 'BASE64URL';
  if (base64Family && !skipsNondigits) { continue; }
  fact("writeFileSync(w, text, '" + name + "'), then the bytes", function () {
    fs.writeFileSync(root + '/w', text, name);
    return fs.readFileSync(root + '/w', 'hex');
  });
  fact("readFileSync(w, '" + name + "')", function () { return fs.readFileSync(root + '/w', name); });
}

// a string with an unpaired surrogate, read from the bytes of it
fs.writeFileSync(root + '/lone', dataOf([0x61, 0x00, 0x00, 0xd8, 0x7a, 0x00]));
var lone = fs.readFileSync(root + '/lone', 'ucs2');
fact('the lone surrogate read from bytes, as units', function () { return lone; });
var loneNames = ['utf8', 'utf-8', 'latin1', 'binary', 'ascii', 'ucs2', 'utf-16le', 'base64', 'base64url', 'hex'];
for (var l = 0; l < loneNames.length; l++) {
  var loneName = loneNames[l];
  fact("writeFileSync(w, lone, '" + loneName + "'), then the bytes", function () {
    fs.writeFileSync(root + '/w', lone, loneName);
    return fs.readFileSync(root + '/w', 'hex');
  });
}
// a pair of surrogates before the digits: on the old road its low
// bytes are `=` and nothing, which ends the digits; on the new one
// the pair is skipped and the digits around it join. Gated with the
// base64 family above, for the same reason
fs.writeFileSync(root + '/pair', dataOf([0x61, 0x62, 0x34, 0x1e, 0x61, 0x62]));
if (skipsNondigits) {
  fact("a string whose pair's low bytes spell digits, as base64", function () {
    var tricky = fs.readFileSync(root + '/pair', 'ucs2');
    fs.writeFileSync(root + '/w', tricky, 'base64');
    return fs.readFileSync(root + '/w', 'hex');
  });
}

// the same, named as an options object's property (the base64 ones
// gated with the family)
var objectNames = ['utf-8', 'latin1', 'ucs2', 'base64url', 'buffer', 'zz', '', 'utf16be'];
for (var j = 0; j < objectNames.length; j++) {
  var named = objectNames[j];
  if ((named === 'base64' || named === 'base64url') && !skipsNondigits) { continue; }
  fact("writeFileSync(w, text, {encoding: '" + named + "'}), then the bytes", function () {
    fs.writeFileSync(root + '/w', text, { encoding: named });
    return fs.readFileSync(root + '/w', 'hex');
  });
  fact("readFileSync(w, {encoding: '" + named + "'})", function () { return fs.readFileSync(root + '/w', { encoding: named }); });
}

// one run of bytes: what is text in utf8, what is not, a null, the
// characters base64 makes nothing of, and two units of utf16le
var run = [0x61, 0xc3, 0xa9, 0xff, 0x80, 0xc0, 0xf5, 0x41, 0x00, 0x22, 0x5c, 0xd8, 0x00, 0x3d, 0x3d, 0x3d, 0x2f, 0x2b, 0x2b, 0x2f, 0x2f, 0x39, 0x41, 0x61, 0x00];
fs.writeFileSync(root + '/run', dataOf(run));
var readNames = ['utf8', 'utf-8', 'UTF-8', 'latin1', 'binary', 'ascii', 'base64', 'base64url', 'hex', 'ucs2', 'ucs-2', 'utf16le', 'utf-16le', 'buffer', ''];
for (var k = 0; k < readNames.length; k++) {
  var readName = readNames[k];
  fact("readFileSync(run, '" + readName + "')", function () { return fs.readFileSync(root + '/run', readName); });
}
// a last byte without a partner makes nothing, in the two-byte encodings
fs.writeFileSync(root + '/odd', dataOf([0x61, 0x00, 0xe9]));
fact("readFileSync(odd, 'ucs2')", function () { return fs.readFileSync(root + '/odd', 'ucs2'); });
fact("readFileSync(odd, 'utf16le')", function () { return fs.readFileSync(root + '/odd', 'utf16le'); });
// an empty file reads as an empty answer, in every encoding
fs.writeFileSync(root + '/empty', '');
fact("readFileSync(empty)", function () { return fs.readFileSync(root + '/empty'); });
fact("readFileSync(empty, 'ucs2')", function () { return fs.readFileSync(root + '/empty', 'ucs2'); });
fact("readFileSync(empty, 'hex')", function () { return fs.readFileSync(root + '/empty', 'hex'); });
fact("readFileSync(empty, 'base64')", function () { return fs.readFileSync(root + '/empty', 'base64'); });

// a write of the two-byte encodings from an array goes as the array: Node ignores the encoding for bytes
fs.writeFileSync(root + '/asArray', dataOf([0x61, 0x62]), 'hex');
fact("the array written with an encoding named is the array", function () { return fs.readFileSync(root + '/asArray', 'hex'); });

// a base64url write: the alphabet of the URL, and no padding on a read
fs.writeFileSync(root + '/padded', dataOf([0xfb, 0xff, 0xbf]));
fact("readFileSync(padded, 'base64')", function () { return fs.readFileSync(root + '/padded', 'base64'); });
fact("readFileSync(padded, 'base64url')", function () { return fs.readFileSync(root + '/padded', 'base64url'); });
fact("writeFileSync(w, '-_-_', 'base64url'), then the bytes", function () {
  fs.writeFileSync(root + '/w', '-_-_', 'base64url');
  return fs.readFileSync(root + '/w', 'hex');
});
fact("writeFileSync(w, '+/+/', 'base64'), then the bytes", function () {
  fs.writeFileSync(root + '/w', '+/+/', 'base64');
  return fs.readFileSync(root + '/w', 'hex');
});
fact("writeFileSync(w, 'YWJj====', 'base64'), then the bytes", function () {
  fs.writeFileSync(root + '/w', 'YWJj====', 'base64');
  return fs.readFileSync(root + '/w', 'hex');
});
fact("writeFileSync(w, 'YWJj', 'base64url'), then the bytes", function () {
  fs.writeFileSync(root + '/w', 'YWJj', 'base64url');
  return fs.readFileSync(root + '/w', 'hex');
});

// the encodings elsewhere: a listing's names, a link's target, a made directory's name
fs.mkdirSync(root + '/e');
fs.writeFileSync(root + '/e/ab', 'x');
fs.symlinkSync(root + '/w', root + '/link');
var listNames = ['utf8', 'hex', 'base64', 'ucs2', 'latin1', 'buffer', 'zz'];
for (var m = 0; m < listNames.length; m++) {
  var listName = listNames[m];
  fact("readdirSync(e, '" + listName + "')[0]", function () { return fs.readdirSync(root + '/e', listName)[0]; });
  fact("readlinkSync(link, '" + listName + "') is the target's length in it", function () { return fs.readlinkSync(root + '/link', listName).length === (root + '/w').length; });
  fact("mkdtempSync(mk, '" + listName + "')", function () { return fs.mkdtempSync(root + '/mk', listName).length === (root + '/mk').length + 6; });
  fact("realpathSync(e, '" + listName + "') is the path's length in it", function () { return fs.realpathSync(root + '/e', listName).length === (root + '/e').length; });
}
fact("readdirSync(e, {withFileTypes: true, encoding: 'base64'})[0].name", function () { return fs.readdirSync(root + '/e', { withFileTypes: true, encoding: 'base64' })[0].name; });
fact("readdirSync(e, {withFileTypes: true, encoding: 'ucs2'})[0].name", function () { return fs.readdirSync(root + '/e', { withFileTypes: true, encoding: 'ucs2' })[0].name; });
// the target's own text is the scratch directory's: compared through a file, never printed
fact("readlinkSync(link, 'base64') is the target in base64", function () {
  fs.writeFileSync(root + '/decoded', fs.readlinkSync(root + '/link', 'base64'), 'base64');
  return fs.readFileSync(root + '/decoded', 'utf8') === root + '/w';
});
