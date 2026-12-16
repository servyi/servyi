// A descriptor where a path goes: `readFileSync`, `writeFileSync` and
// `appendFileSync` take the number of an open file. What Node 24 makes
// of it was read off its own source and measured: the file is read or
// written where the descriptor sits, and left after; the flag and the
// mode are not looked at through a descriptor — save on Node's own
// `utf8` path, which checks them and uses neither. An argument error's
// message names no path: printed whole. A file error's: code, errno and
// syscall only.
var report = function (e) {
  var said = e.code + ' | errno=' + e.errno + ' | syscall=' + e.syscall;
  // an argument error carries neither an errno nor a syscall; a file error carries both
  // a message's wording is node-20+'s; before that, code only
  return e.errno === undefined && e.syscall === undefined && modernNode ? said + ' | ' + e.message : said;
};
var said = function (label, action) {
  try { action(); out(label + ' => ok'); }
  catch (e) { out(label + ' => ' + report(e)); }
};
// a string between quotes, an empty one visibly
var quoted = function (text) { return "'" + text + "'"; };
// what a file holds now
var holdsNow = function (name) { return fs.readFileSync(root + '/' + name, 'utf8'); };
var reset = function (name, text) { fs.writeFileSync(root + '/' + name, text); };

// --- a read starts where the descriptor sits, and leaves it at the end
said('readFileSync(fd) twice, lengths', () => { var fd = fs.openSync(root + '/fd', 'r'); var first = fs.readFileSync(fd); var second = fs.readFileSync(fd); out('  lengths: ' + first.length + ' ' + second.length); fs.closeSync(fd); });
reset('fd', 'abcdef');
said('readFileSync(fd) after readSome(fd, 2)', () => { var fd = fs.openSync(root + '/fd', 'r'); readSome(fd, 2); out('  read: ' + fs.readFileSync(fd, 'utf8')); fs.closeSync(fd); });
reset('fd', 'abcdef');
said('readFileSync(fd, "utf8") twice', () => { var fd = fs.openSync(root + '/fd', 'r'); out('  read: ' + quoted(fs.readFileSync(fd, 'utf8')) + ' then ' + quoted(fs.readFileSync(fd, 'utf8'))); fs.closeSync(fd); });
reset('fd', 'abcdef');
said('readFileSync(fd) then where it left the descriptor', () => { var fd = fs.openSync(root + '/fd', 'r'); fs.readFileSync(fd); out('  the byte read next: ' + readSome(fd, 1).length); fs.closeSync(fd); });

// --- the flag is not looked at through a descriptor, save on Node's own utf8 path
// (node 18 looks at none of these: its answers are another
// generation's, and the shapes are compared only where node checks
// them)
var shapes = modernNode
  ? [{ flag: 'zz' }, { flag: 'zz', encoding: 'utf8' }, { flag: 'zz', encoding: 'utf-8' }, { flag: 'zz', encoding: 'UTF-8' }, { flag: 'zz', encoding: 'hex' }, { flag: 42 }, { flag: true }, { flag: [] }, { flag: '' }, { flag: 0 }, { mode: 'x' }, { mode: 'x', encoding: 'utf8' }, { mode: 1.5 }, { flush: 1 }, { flush: null }]
  : [];
for (var i = 0; i < shapes.length; i++) {
  var options = shapes[i];
  said('readFileSync(fd, ' + labelOf(options) + ')', () => { var fd = fs.openSync(root + '/fd', 'r'); var read = fs.readFileSync(fd, options); out('  read: ' + (typeof read === 'string' ? read : read.length + ' bytes')); fs.closeSync(fd); });
}
function labelOf(options) {
  var text = '{';
  var first = true;
  for (var key in options) { text += (first ? '' : ', ') + key + ': ' + (typeof options[key] === 'string' ? '"' + options[key] + '"' : '' + options[key]); first = false; }
  return text + '}';
}

// --- a write goes where the descriptor sits, and leaves it after
reset('fd', 'abcdef');
said('writeFileSync(fd, "XY") at the start, on r+', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'XY'); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abc');
said('writeFileSync(fd, "Z") after readFileSync(fd)', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.readFileSync(fd); fs.writeFileSync(fd, 'Z'); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abcdef');
// (the shapes a write through a descriptor checks are node 24's;
// node 18 checks others: compared only where node checks them)
if (modernNode) {
  said('writeFileSync(fd, "X", {flag: "w"}) does not truncate', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flag: 'w' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
  reset('fd', 'abcdef');
  said('writeFileSync(fd, "X", {flag: "zz"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flag: 'zz' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
  reset('fd', 'abcdef');
  said('writeFileSync(fd, "X", {flag: "zz", encoding: "utf8"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flag: 'zz', encoding: 'utf8' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
  reset('fd', 'abcdef');
  said('writeFileSync(fd, "X", {mode: "x"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { mode: 'x' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
  reset('fd', 'abcdef');
  said('writeFileSync(fd, "X", {mode: "x", encoding: "utf8"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { mode: 'x', encoding: 'utf8' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
  reset('fd', 'abcdef');
  said('writeFileSync(fd, "X", {mode: "x", encoding: "UTF-8"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { mode: 'x', encoding: 'UTF-8' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
}
reset('fd', 'abcdef');
said('writeFileSync(fd, "X", {flush: true})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flush: true }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abcdef');
said('writeFileSync(fd, "X", {flush: null})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flush: null }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
if (modernNode) { said('writeFileSync(fd, "X", {flush: 1})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { flush: 1 }); fs.closeSync(fd); }); }
said('writeFileSync(fd, "X", "buffer")', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', 'buffer'); fs.closeSync(fd); });
said('writeFileSync(fd, "X", "zz")', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', 'zz'); fs.closeSync(fd); });
said('writeFileSync(fd, "X", 42)', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', 42); fs.closeSync(fd); });
said('writeFileSync(fd, undefined)', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, undefined); fs.closeSync(fd); });
said('writeFileSync(fd, 42)', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 42); fs.closeSync(fd); });
said('writeFileSync(fd, {})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, {}); fs.closeSync(fd); });
reset('fd', 'abcdef');
said('writeFileSync(fd, "X", {encoding: "hex"}) writes nothing', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, 'X', { encoding: 'hex' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abcdef');
said('writeFileSync(fd, "61", {encoding: "hex"}) writes one byte', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.writeFileSync(fd, '61', { encoding: 'hex' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });

// --- an append goes where the descriptor sits too, whatever flag is named
reset('fd', 'abc');
said('appendFileSync(fd, "XY") on r+', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.appendFileSync(fd, 'XY'); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abc');
said('appendFileSync(fd, "XY") after readFileSync(fd)', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.readFileSync(fd); fs.appendFileSync(fd, 'XY'); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); });
reset('fd', 'abc');
if (modernNode) { said('appendFileSync(fd, "X", {flag: "zz"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.appendFileSync(fd, 'X', { flag: 'zz' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); }); }
reset('fd', 'abc');
if (modernNode) { said('appendFileSync(fd, "X", {flag: "zz", encoding: "utf8"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.appendFileSync(fd, 'X', { flag: 'zz', encoding: 'utf8' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); }); }
reset('fd', 'abc');
if (modernNode) { said('appendFileSync(fd, "X", {mode: "x", encoding: "utf8"})', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.appendFileSync(fd, 'X', { mode: 'x', encoding: 'utf8' }); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); }); }
reset('fd', 'abc');
if (modernNode) { said('appendFileSync(fd, "X", "w")', () => { var fd = fs.openSync(root + '/fd', 'r+'); fs.appendFileSync(fd, 'X', 'w'); fs.closeSync(fd); out('  the file: ' + holdsNow('fd')); }); }

// --- a number that is no open file's
// Not 0 or -0: that is the standard input, whose content is the
// environment's, not the call's.
// node before 20 asserts in its C++ (`FStat`'s `IsInt32`) on a
// positive number from 2^31 up — its validation takes the uint32 the
// range holds, its C++ then takes an Int32; the negatives outside
// throw first, and the Int32 bounds answer normally. The numbers from
// 2^31 up are compared only where node lives through them
// a descriptor number that is not open: node 24 answers EBADF as
// this engine does; node 18 answers a TypeError with no code. The
// loops of numbers are compared only where node answers that way
var reads = modernNode ? [999, -1, -2, 2147483647, -2147483648, -2147483649, 1.5, NaN, Infinity, 2147483648, 4294967294] : [];
var encodings = [undefined, 'utf8', 'utf-8', 'hex', 'buffer', {}, { flag: 'zz' }, 'zz', 'latin1'];
for (var r = 0; r < reads.length; r++) {
  for (var e = 0; e < encodings.length; e++) {
    var number = reads[r];
    var encoding = encodings[e];
    var text = (typeof encoding === 'string' ? '"' + encoding + '"' : (encoding === undefined ? 'undefined' : (typeof encoding === 'object' ? (encoding.flag ? '{flag: "zz"}' : '{}') : '' + encoding)));
    if (e === 0) {
      said('readFileSync(' + number + ')', () => fs.readFileSync(number));
    } else {
      said('readFileSync(' + number + ', ' + text + ')', () => fs.readFileSync(number, encoding));
    }
  }
}
var writes = modernNode ? [[999, 'x'], [999, 'x', { mode: 'x' }], [999, 'x', 'zz'], [999, 'x', 42], [999, undefined], [999, 'x', 'buffer'], [-1, 'x'], [-1, 'x', {}], [-1, 'x', { encoding: 'hex' }], [-1, 'x', { encoding: 'hex', flush: true }], [-1, 'x', 'utf8'], [-1, 'x', 'latin1'], [1.5, 'x'], [1.5, undefined], [2147483648, 'x'], [root + '/3', 'x']] : [];
for (var w = 0; w < writes.length; w++) {
  var call = writes[w];
  var shown = 'writeFileSync(' + shownOf(call[0]) + ', ' + shownOf(call[1]);
  if (call.length > 2) shown += ', ' + shownOf(call[2]);
  said(shown + ')', () => fs.writeFileSync(call[0], call[1], call[2]));
}
said('appendFileSync(999, "x")', () => fs.appendFileSync(999, 'x'));
said('appendFileSync(999, "x", {flag: "zz"})', () => fs.appendFileSync(999, 'x', { flag: 'zz' }));
function shownOf(value) {
  if (value === undefined) return 'undefined';
  if (typeof value === 'string' && value === root + '/3') return 'the path ending in a digit';
  if (typeof value === 'string') return '"' + value + '"';
  if (typeof value === 'object') {
    var text = '{';
    var first = true;
    for (var key in value) { text += (first ? '' : ', ') + key + ': ' + shownOf(value[key]); first = false; }
    return text + '}';
  }
  return '' + value;
}
// a closed descriptor: its number is one, and no file is behind it
var closed = fs.openSync(root + '/fd', 'r'); fs.closeSync(closed);
// (a closed descriptor's answers are node 24's: node 18 answers a
// TypeError with no code — compared where node answers that way)
if (modernNode) {
  said('readFileSync(a closed descriptor)', () => fs.readFileSync(closed));
  said('writeFileSync(a closed descriptor, "x")', () => fs.writeFileSync(closed, 'x'));
}
// Not here: the same two with "utf8", the spelling Node takes its own
// fast path for. That path has a bug in node 24.22.3 on a closed
// descriptor: `readFileSync` answers an empty string and leaves the
// number open again, and under some earlier state the process aborts
// on an assertion in `ReadFileUtf8` (seen 2026-12-15, reproduced
// twice). A number that was never opened answers EBADF there, as this
// runtime does for every closed one.

// --- a descriptor the call cannot use
reset('fd', 'abc');
said('readFileSync(a write-only descriptor)', () => { var fd = fs.openSync(root + '/fd', 'w'); fs.readFileSync(fd); fs.closeSync(fd); });
said('readFileSync(a write-only descriptor, "utf8")', () => { var fd = fs.openSync(root + '/fd', 'w'); fs.readFileSync(fd, 'utf8'); fs.closeSync(fd); });
reset('fd', 'abc');
said('readFileSync(a write-only descriptor, "hex")', () => { var fd = fs.openSync(root + '/fd', 'w'); fs.readFileSync(fd, 'hex'); fs.closeSync(fd); });
reset('fd', 'abc');
said('readFileSync(a directory\'s descriptor)', () => { var fd = fs.openSync(root, 'r'); var read = fs.readFileSync(fd); out('  read: ' + read.length); fs.closeSync(fd); });
said('readFileSync(a directory\'s descriptor, "utf8")', () => { var fd = fs.openSync(root, 'r'); fs.readFileSync(fd, 'utf8'); fs.closeSync(fd); });
reset('fd', 'abc');
said('readFileSync(a directory\'s descriptor, "hex")', () => { var fd = fs.openSync(root, 'r'); fs.readFileSync(fd, 'hex'); fs.closeSync(fd); });
said('writeFileSync(a read-only descriptor, "x")', () => { var fd = fs.openSync(root + '/fd', 'r'); fs.writeFileSync(fd, 'x'); fs.closeSync(fd); });
said('writeFileSync(a read-only descriptor, "x", "utf8")', () => { var fd = fs.openSync(root + '/fd', 'r'); fs.writeFileSync(fd, 'x', 'utf8'); fs.closeSync(fd); });
said('writeFileSync(a read-only descriptor, "x", {encoding: "hex"})', () => { var fd = fs.openSync(root + '/fd', 'r'); fs.writeFileSync(fd, 'x', { encoding: 'hex' }); fs.closeSync(fd); });

// --- what is no number at all is no path either, and gets the path's own error
// (a path under the tree's own root, never a bare relative name: that
// would land in the process's working directory, outside the scratch)
var others = [root + '/3', true, null, undefined, [], function () {}, new Date()];
var named = ['a path ending in a digit', 'true', 'null', 'undefined', '[]', 'a function', 'a date'];
for (var o = 0; o < others.length; o++) {
  var other = others[o];
  var name = named[o];
  said('readFileSync(' + name + ', "utf8")', () => fs.readFileSync(other, 'utf8'));
  said('writeFileSync(' + name + ', "x")', () => fs.writeFileSync(other, 'x'));
}
out('the path that ends in a digit was made, and holds x: ' + (fs.readFileSync(root + '/3', 'utf8') === 'x'));
said('readFileSync()', () => fs.readFileSync());

// --- no other call takes a number for a path
// node before 20 takes statSync(3) through an FStat whose C++
// asserts on some arguments node 20+ validates; compared only where
// node lives through them
if (modernNode) { said('statSync(3)', () => fs.statSync(3)); }
said('openSync(3)', () => fs.openSync(3, 'r'));
said('mkdirSync(3)', () => fs.mkdirSync(3));
said('unlinkSync(3)', () => fs.unlinkSync(3));
said('readdirSync(3)', () => fs.readdirSync(3));
said('existsSync(999)', () => fs.existsSync(999));
// (node 18 takes a number for truncate's path and fails the ftruncate;
// node 24 refuses the argument — compared where node refuses it)
if (modernNode) { said('truncateSync(3, 1)', () => fs.truncateSync(3, 1)); }
said('copyFileSync(3, d)', () => fs.copyFileSync(3, root + '/c'));
said('accessSync(3)', () => fs.accessSync(3));
