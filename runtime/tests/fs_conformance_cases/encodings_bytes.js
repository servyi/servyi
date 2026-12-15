// Every encoding on many runs of bytes. The files were made by the
// harness under seed/, never by the fs under test: for every base64
// group shape from the empty file up, sizes around the powers of two,
// and one of several pages — and three patterns, the byte values in
// order, bytes without a pattern, and a UTF-8 text cut where the
// length falls. Every answer is printed whole, named by its pattern
// and length, never by its path; a byte that decodes to a line break
// breaks the line on both sides alike.
var lengths = [];
for (var i = 0; i <= 67; i++) { lengths.push(i); }
lengths.push(255); lengths.push(256); lengths.push(257); lengths.push(1000); lengths.push(4096);
var patterns = ['cycling', 'random', 'text'];
var encodings = ['utf8', 'utf-8', 'UTF8', 'latin1', 'binary', 'ascii', 'hex', 'HEX', 'base64', 'Base64'];
for (var p = 0; p < patterns.length; p++) {
  for (var l = 0; l < lengths.length; l++) {
    var named = patterns[p] + '-' + lengths[l];
    var file = root + '/seed/' + named + '.bin';
    var plain = fs.readFileSync(file);
    out(named + ' bytes ' + plain.length + ' ' + plain.join(','));
    for (var e = 0; e < encodings.length; e++) {
      out(named + ' ' + encodings[e] + ' ' + fs.readFileSync(file, encodings[e]));
    }
  }
}
