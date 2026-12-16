// How Node checks an argument, part two: the order it checks them in —
// node-20+: this case pins that node generation's own checking
// order and codes; an older node checks in another order and
// answers other codes
// requires-node-20+
// read off Node 24's own source, where each check throws before the
// next is reached — and the option objects of the directory calls. An
// argument error's message names no path: printed whole. A file
// error's names its scratch directory: code, errno and syscall only.
var report = function (e) {
  var said = e.code + ' | errno=' + e.errno + ' | syscall=' + e.syscall;
  // an argument error carries neither an errno nor a syscall; a file error carries both
  // a message's wording and check order are node-20+'s; before that, code only
  return e.errno === undefined && e.syscall === undefined && modernNode ? said + ' | ' + e.message : said;
};
var said = function (label, action) {
  try { action(); out(label + ' => ok'); }
  catch (e) { out(label + ' => ' + report(e)); }
};
// like `said`, and tells what the call answered
var bytes = function (r) {
  var text = 'bytes(' + r.length + ')';
  for (var i = 0; i < r.length; i++) text += ' ' + r[i];
  return text;
};
// a list of bytes is a list, whether node answers a Buffer or this runtime an array
var show = function (r) {
  if (r === undefined) return 'undefined';
  if (typeof r === 'string') return "'" + r + "'";
  if (r !== null && typeof r === 'object' && typeof r.length === 'number') return bytes(r);
  return '' + r;
};
// the text of a byte answer, read back through a file: the same road in both engines
var textOf = function (data) {
  fs.writeFileSync(root + '/decoded', dataOf(data));
  return fs.readFileSync(root + '/decoded', 'utf8');
};
var fact = function (label, action) {
  try { out(label + ' => ok ' + show(action())); }
  catch (e) { out(label + ' => ' + report(e)); }
};
var number = 0;
var fresh = function () { number = number + 1; return root + '/n' + number; };
fs.writeFileSync(root + '/f', 'hello');
fs.mkdirSync(root + '/d');
fs.writeFileSync(root + '/d/x', 'x');

// --- a read: the options, their encoding, then the path, then the flag, then the file
var missing = root + '/absent';
said('readFileSync({}, 42)', () => fs.readFileSync({}, 42));
said('readFileSync({}, "zz")', () => fs.readFileSync({}, 'zz'));
said('readFileSync({}, {flag: "zz"})', () => fs.readFileSync({}, { flag: 'zz' }));
said('readFileSync({}, {flag: "zz", encoding: "utf8"})', () => fs.readFileSync({}, { flag: 'zz', encoding: 'utf8' }));
said('readFileSync({}, {flag: "zz", encoding: "hex"})', () => fs.readFileSync({}, { flag: 'zz', encoding: 'hex' }));
said('readFileSync({}, {mode: "x"})', () => fs.readFileSync({}, { mode: 'x' }));
said('readFileSync(absent, {flag: "zz"})', () => fs.readFileSync(missing, { flag: 'zz' }));
said('readFileSync(absent, {flag: 42})', () => fs.readFileSync(missing, { flag: 42 }));
said('readFileSync(absent, {flag: true})', () => fs.readFileSync(missing, { flag: true }));
said('readFileSync(absent, {flag: []})', () => fs.readFileSync(missing, { flag: [] }));
said('readFileSync(absent, {flag: ""})', () => fs.readFileSync(missing, { flag: '' }));
said('readFileSync(absent, {flag: 0})', () => fs.readFileSync(missing, { flag: 0 }));
said('readFileSync(absent, {flag: null})', () => fs.readFileSync(missing, { flag: null }));
said('readFileSync(absent, "buffer")', () => fs.readFileSync(missing, 'buffer'));
said('readFileSync(absent, {encoding: 42})', () => fs.readFileSync(missing, { encoding: 42 }));
said('readFileSync(absent, {encoding: ""})', () => fs.readFileSync(missing, { encoding: '' }));
said('readFileSync(absent, null)', () => fs.readFileSync(missing, null));
said('readFileSync(absent, {flush: 1})', () => fs.readFileSync(missing, { flush: 1 }));
said('readFileSync(absent, {flag: 42, encoding: "utf8"})', () => fs.readFileSync(missing, { flag: 42, encoding: 'utf8' }));
fact('readFileSync(f, "buffer")', () => fs.readFileSync(root + '/f', 'buffer'));
fact('readFileSync(f, {encoding: "buffer"})', () => fs.readFileSync(root + '/f', { encoding: 'buffer' }));

// --- a write: the options, their encoding, flush, the data, then the path, the flag, the mode, the file
said('writeFileSync({}, "x", {flag: "zz"})', () => fs.writeFileSync({}, 'x', { flag: 'zz' }));
said('writeFileSync({}, "x", {mode: "x"})', () => fs.writeFileSync({}, 'x', { mode: 'x' }));
said('writeFileSync({}, undefined)', () => fs.writeFileSync({}, undefined));
said('writeFileSync({}, {}, "x")', () => fs.writeFileSync({}, {}, 'x'));
said('writeFileSync({}, {}, {flag: "zz"})', () => fs.writeFileSync({}, {}, { flag: 'zz' }));
said('writeFileSync({}, "x", "buffer")', () => fs.writeFileSync({}, 'x', 'buffer'));
said('writeFileSync({}, "x", "zz")', () => fs.writeFileSync({}, 'x', 'zz'));
said('writeFileSync({}, "x", 42)', () => fs.writeFileSync({}, 'x', 42));
said('writeFileSync({}, "x", {flush: 1})', () => fs.writeFileSync({}, 'x', { flush: 1 }));
said('writeFileSync({}, "x", {flush: null})', () => fs.writeFileSync({}, 'x', { flush: null }));
said('writeFileSync({}, "x", {flush: "yes"})', () => fs.writeFileSync({}, 'x', { flush: 'yes' }));
said('writeFileSync({}, "x", {flag: 42})', () => fs.writeFileSync({}, 'x', { flag: 42 }));
said('writeFileSync({}, "x", {flag: true})', () => fs.writeFileSync({}, 'x', { flag: true }));
said('writeFileSync(absent, "x", {flag: true})', () => fs.writeFileSync(fresh(), 'x', { flag: true }));
said('writeFileSync(absent, "x", {flag: []})', () => fs.writeFileSync(fresh(), 'x', { flag: [] }));
said('writeFileSync(absent, "x", {flag: ["w"]})', () => fs.writeFileSync(fresh(), 'x', { flag: ['w'] }));
said('writeFileSync(absent, "x", {flag: ""})', () => fs.writeFileSync(fresh(), 'x', { flag: '' }));
said('writeFileSync(absent, "x", {flag: 0})', () => fs.writeFileSync(fresh(), 'x', { flag: 0 }));
said('writeFileSync(absent, "x", {flag: null})', () => fs.writeFileSync(fresh(), 'x', { flag: null }));
said('writeFileSync(absent, "x", {flag: 1})', () => fs.writeFileSync(fresh(), 'x', { flag: 1 }));
said('writeFileSync(absent, "x", {mode: true})', () => fs.writeFileSync(fresh(), 'x', { mode: true }));
said('writeFileSync(absent, "x", {mode: 1.5})', () => fs.writeFileSync(fresh(), 'x', { mode: 1.5 }));
said('writeFileSync(absent, "x", {mode: null})', () => fs.writeFileSync(fresh(), 'x', { mode: null }));
said('writeFileSync(absent, "x", {mode: undefined})', () => fs.writeFileSync(fresh(), 'x', { mode: undefined }));
said('writeFileSync(absent, "x", {mode: "8"})', () => fs.writeFileSync(fresh(), 'x', { mode: '8' }));
said('writeFileSync(absent, "x", {mode: "-0"})', () => fs.writeFileSync(fresh(), 'x', { mode: '-0' }));
said('writeFileSync(absent, "x", {mode: "40000000000"})', () => fs.writeFileSync(fresh(), 'x', { mode: '40000000000' }));
said('writeFileSync(absent, "x", {mode: "77777777777777777777777"})', () => fs.writeFileSync(fresh(), 'x', { mode: '77777777777777777777777' }));
said('writeFileSync(absent, "x", {mode: 1e21})', () => fs.writeFileSync(fresh(), 'x', { mode: 1e21 }));
said('writeFileSync(absent, "x", {mode: 68719476735})', () => fs.writeFileSync(fresh(), 'x', { mode: 68719476735 }));
said('writeFileSync(absent, "x", {mode: 9007199254740992})', () => fs.writeFileSync(fresh(), 'x', { mode: 9007199254740992 }));
said('writeFileSync(absent, "x", {mode: NaN})', () => fs.writeFileSync(fresh(), 'x', { mode: NaN }));
said('writeFileSync(absent, "x", {mode: Infinity})', () => fs.writeFileSync(fresh(), 'x', { mode: Infinity }));
said('writeFileSync(absent, "x", {mode: "1e21"})', () => fs.writeFileSync(fresh(), 'x', { mode: '1e21' }));
said('writeFileSync(absent, "x", {mode: "0x1a4"})', () => fs.writeFileSync(fresh(), 'x', { mode: '0x1a4' }));
said('writeFileSync(absent, "x", {mode: " 644"})', () => fs.writeFileSync(fresh(), 'x', { mode: ' 644' }));
said('writeFileSync(absent, "x", {mode: "6_44"})', () => fs.writeFileSync(fresh(), 'x', { mode: '6_44' }));
said('writeFileSync(absent, "x", {mode: []})', () => fs.writeFileSync(fresh(), 'x', { mode: [] }));
said('writeFileSync(absent, "x", {mode: {}})', () => fs.writeFileSync(fresh(), 'x', { mode: {} }));
said('writeFileSync(absent, "x", {flag: "zz", mode: "x"})', () => fs.writeFileSync(fresh(), 'x', { flag: 'zz', mode: 'x' }));
said('writeFileSync(absent, "x", {flag: "zz", encoding: "zz"})', () => fs.writeFileSync(fresh(), 'x', { flag: 'zz', encoding: 'zz' }));
said('writeFileSync(absent, "x", {mode: "x", encoding: "zz"})', () => fs.writeFileSync(fresh(), 'x', { mode: 'x', encoding: 'zz' }));
said('writeFileSync(absent, undefined)', () => fs.writeFileSync(fresh(), undefined));
said('writeFileSync(absent, 42)', () => fs.writeFileSync(fresh(), 42));
said('writeFileSync(absent, null)', () => fs.writeFileSync(fresh(), null));
said('writeFileSync(absent, true)', () => fs.writeFileSync(fresh(), true));
said('writeFileSync(absent, {})', () => fs.writeFileSync(fresh(), {}));
// the mode a string spells is the mode the file is made with
var made = fresh();
fs.writeFileSync(made, 'x', { mode: '640' });
out('writeFileSync(…, {mode: "640"}) made owner-readable and -writable, nobody else: ' + ((fs.statSync(made).mode & 0o600) === 0o600 && (fs.statSync(made).mode & 0o022) === 0));
made = fresh();
fs.writeFileSync(made, 'x', 'utf-8', { mode: 0 });
fs.closeSync(fs.openSync(made, 'r'));
out('writeFileSync(…, "utf-8") with a fourth argument ignored: ' + (fs.readFileSync(made, 'utf8') === 'x'));

// --- an append is a write whose flag is forced
said('appendFileSync({}, "x", {flag: "zz"})', () => fs.appendFileSync({}, 'x', { flag: 'zz' }));
said('appendFileSync(absent, "x", {flag: "zz"})', () => fs.appendFileSync(fresh(), 'x', { flag: 'zz' }));
said('appendFileSync(absent, "x", "zz")', () => fs.appendFileSync(fresh(), 'x', 'zz'));
said('appendFileSync(absent, "x", {mode: "x"})', () => fs.appendFileSync(fresh(), 'x', { mode: 'x' }));
said('appendFileSync(absent, "x", {flag: "w"})', () => fs.appendFileSync(fresh(), 'x', { flag: 'w' }));
var appended = fresh();
fs.writeFileSync(appended, 'abc');
fs.appendFileSync(appended, 'd');
out('appendFileSync keeps what was there: ' + (fs.readFileSync(appended, 'utf8') === 'abcd'));

// --- open: the path, then the flag, then the mode
// a string mode aborts node before 20 (`Open`'s `IsInt32` assertion);
// node 20+ validates — the lines compare only where node lives
if (modernNode) {
  said('openSync({}, "zz", "x")', () => fs.openSync({}, 'zz', 'x'));
  said('openSync(absent, "zz", "x")', () => fs.openSync(missing, 'zz', 'x'));
  said('openSync(absent, "w", "x")', () => fs.openSync(fresh(), 'w', 'x'));
}
if (modernNode) { said('openSync(absent, true)', () => fs.openSync(fresh(), true)); }
if (modernNode) { said('openSync(absent, [])', () => fs.openSync(fresh(), [])); }
if (modernNode) { said('openSync(absent, "")', () => fs.openSync(fresh(), '')); }
if (modernNode) { said('openSync(absent, 1.5)', () => fs.openSync(fresh(), 1.5)); }
if (modernNode) { said('openSync(absent, "w", null)', () => fs.openSync(fresh(), 'w', null)); }
if (modernNode) { said('openSync(absent, "w", undefined)', () => fs.openSync(fresh(), 'w', undefined)); }
if (modernNode) { said('openSync(absent, "w", {})', () => fs.openSync(fresh(), 'w', {})); }
if (modernNode) { said('openSync(absent, "w", true)', () => fs.openSync(fresh(), 'w', true)); }
if (modernNode) { said('openSync(absent, "w", "")', () => fs.openSync(fresh(), 'w', '')); }
if (modernNode) { said('openSync(absent, "w", "1.5")', () => fs.openSync(fresh(), 'w', '1.5')); }
if (modernNode) { said('openSync(absent, "w", "-1")', () => fs.openSync(fresh(), 'w', '-1')); }
if (modernNode) { said('openSync(absent, "w", "0999")', () => fs.openSync(fresh(), 'w', '0999')); }
if (modernNode) { said('openSync(absent, "w", "00640")', () => fs.openSync(fresh(), 'w', '00640')); }
if (modernNode) { said('openSync(absent, "w", "0")', () => fs.openSync(fresh(), 'w', '0')); }
if (modernNode) { said('openSync(absent, "w", -0)', () => fs.openSync(fresh(), 'w', -0)); }
if (modernNode) { said('openSync(absent, "w", 2147483647)', () => fs.closeSync(fs.openSync(fresh(), 'w', 2147483647))); }

// --- a directory: its options before its path
said('mkdirSync({}, {recursive: 0})', () => fs.mkdirSync({}, { recursive: 0 }));
said('mkdirSync({}, {mode: "x"})', () => fs.mkdirSync({}, { mode: 'x' }));
said('mkdirSync(42, "x")', () => fs.mkdirSync(42, 'x'));
said('mkdirSync(42, true)', () => fs.mkdirSync(42, true));
said('mkdirSync(42, 42)', () => fs.mkdirSync(42, 42));
said('mkdirSync(42, [])', () => fs.mkdirSync(42, []));
said('mkdirSync(42, null)', () => fs.mkdirSync(42, null));
said('mkdirSync(fresh, {recursive: 0, mode: "x"})', () => fs.mkdirSync(fresh(), { recursive: 0, mode: 'x' }));
said('mkdirSync(fresh, {recursive: true, mode: "x"})', () => fs.mkdirSync(fresh(), { recursive: true, mode: 'x' }));
said('mkdirSync(fresh, {recursive: 1})', () => fs.mkdirSync(fresh(), { recursive: 1 }));
said('mkdirSync(fresh, {recursive: null})', () => fs.mkdirSync(fresh(), { recursive: null }));
said('mkdirSync(fresh, {mode: 1.5})', () => fs.mkdirSync(fresh(), { mode: 1.5 }));
said('mkdirSync(fresh, {mode: true})', () => fs.mkdirSync(fresh(), { mode: true }));
said('mkdirSync(fresh, {mode: null})', () => fs.mkdirSync(fresh(), { mode: null }));
said('mkdirSync(fresh, {mode: "8"})', () => fs.mkdirSync(fresh(), { mode: '8' }));
said('mkdirSync(fresh, {mode: "1.5"})', () => fs.mkdirSync(fresh(), { mode: '1.5' }));
said('mkdirSync(fresh, "x")', () => fs.mkdirSync(fresh(), 'x'));
said('mkdirSync(fresh, 1.5)', () => fs.mkdirSync(fresh(), 1.5));
said('mkdirSync(fresh, true)', () => fs.mkdirSync(fresh(), true));
said('mkdirSync(fresh, "640")', () => fs.mkdirSync(fresh(), '640'));
made = fresh();
fs.mkdirSync(made, { mode: '640' });
out('mkdirSync(…, {mode: "640"}) made owner-readable and -writable, nobody else: ' + ((fs.statSync(made).mode & 0o600) === 0o600 && (fs.statSync(made).mode & 0o022) === 0));
fact('mkdirSync(fresh, {recursive: true, mode: "x"})', () => fs.mkdirSync(fresh(), { recursive: true, mode: 'x' }));
fact('mkdirSync(existing, {recursive: true, mode: "x"})', () => fs.mkdirSync(root + '/d', { recursive: true, mode: 'x' }));
fact('mkdirSync(existing, {recursive: true, mode: 1.5})', () => fs.mkdirSync(root + '/d', { recursive: true, mode: 1.5 }));

// --- removal: rm checks its options before the path; rmdir the other way round
var full = root + '/full', file = root + '/toBeRemoved';
fs.mkdirSync(full); fs.writeFileSync(full + '/inner', 'i');
fs.writeFileSync(file, 'f');
said('rmSync({}, {recursive: 0})', () => fs.rmSync({}, { recursive: 0 }));
said('rmSync({}, {recursive: true, force: true})', () => fs.rmSync({}, { recursive: true, force: true }));
said('rmSync(file, "x")', () => fs.rmSync(file, 'x'));
said('rmSync(file, null)', () => fs.rmSync(file, null));
said('rmSync(file, 0)', () => fs.rmSync(file, 0));
said('rmSync(file, {recursive: "yes"})', () => fs.rmSync(file, { recursive: 'yes' }));
said('rmSync(file, {recursive: null})', () => fs.rmSync(file, { recursive: null }));
said('rmSync(file, {force: null})', () => fs.rmSync(file, { force: null }));
said('rmSync(file, {force: 1})', () => fs.rmSync(file, { force: 1 }));
said('rmSync(file, {retryDelay: "x"})', () => fs.rmSync(file, { retryDelay: 'x' }));
said('rmSync(file, {retryDelay: -1})', () => fs.rmSync(file, { retryDelay: -1 }));
said('rmSync(file, {retryDelay: 1.5})', () => fs.rmSync(file, { retryDelay: 1.5 }));
said('rmSync(file, {retryDelay: null})', () => fs.rmSync(file, { retryDelay: null }));
said('rmSync(file, {maxRetries: -1})', () => fs.rmSync(file, { maxRetries: -1 }));
said('rmSync(file, {maxRetries: "1"})', () => fs.rmSync(file, { maxRetries: '1' }));
said('rmSync(file, {maxRetries: 1.5})', () => fs.rmSync(file, { maxRetries: 1.5 }));
said('rmSync(file, {maxRetries: 4294967296})', () => fs.rmSync(file, { maxRetries: 4294967296 }));
said('rmSync(absent)', () => fs.rmSync(missing));
said('rmSync(absent, {force: false, recursive: true})', () => fs.rmSync(missing, { recursive: true, force: false }));
said('rmSync(absent, {force: true})', () => fs.rmSync(missing, { force: true }));
said('rmSync(absent, {force: true, recursive: true})', () => fs.rmSync(missing, { force: true, recursive: true }));
said('rmSync(absent, {maxRetries: "1", recursive: 0})', () => fs.rmSync(missing, { maxRetries: '1', recursive: 0 }));
said('rmSync(full, {force: true})', () => fs.rmSync(full, { force: true }));
said('rmSync(full, {recursive: false})', () => fs.rmSync(full, { recursive: false }));
said('rmSync(full, {recursive: "yes", force: true})', () => fs.rmSync(full, { recursive: 'yes', force: true }));
said('rmSync(file, {recursive: true})', () => fs.rmSync(file, { recursive: true }));
out('rmSync(file, {recursive: true}) removed the file: ' + (fs.existsSync(file) === false));
said('rmSync(full, {recursive: true, force: true})', () => fs.rmSync(full, { recursive: true, force: true }));
out('rmSync(full, {recursive: true}) removed the tree: ' + (fs.existsSync(full) === false));
said('rmdirSync({}, {recursive: 0})', () => fs.rmdirSync({}, { recursive: 0 }));
said('rmdirSync(absent)', () => fs.rmdirSync(missing));
said('rmdirSync(absent, {recursive: true})', () => fs.rmdirSync(missing, { recursive: true }));
said('rmdirSync(absent, 42)', () => fs.rmdirSync(missing, 42));
said('rmdirSync(absent, null)', () => fs.rmdirSync(missing, null));
said('rmdirSync(absent, "x")', () => fs.rmdirSync(missing, 'x'));
said('rmdirSync(absent, {recursive: "yes"})', () => fs.rmdirSync(missing, { recursive: 'yes' }));
said('rmdirSync(absent, {retryDelay: "x"})', () => fs.rmdirSync(missing, { retryDelay: 'x' }));
said('rmdirSync(absent, {retryDelay: -1})', () => fs.rmdirSync(missing, { retryDelay: -1 }));
said('rmdirSync(absent, {maxRetries: -1})', () => fs.rmdirSync(missing, { maxRetries: -1 }));
said('rmdirSync(absent, {force: true})', () => fs.rmdirSync(missing, { force: true }));
fs.mkdirSync(root + '/e');
said('rmdirSync(empty, {recursive: true})', () => fs.rmdirSync(root + '/e', { recursive: true }));
fs.mkdirSync(root + '/e'); fs.writeFileSync(root + '/e/i', 'i');
said('rmdirSync(full, {recursive: false})', () => fs.rmdirSync(root + '/e', { recursive: false }));
said('rmdirSync(full, {recursive: true, retryDelay: 1, maxRetries: 2})', () => fs.rmdirSync(root + '/e', { recursive: true, retryDelay: 1, maxRetries: 2 }));
fs.writeFileSync(root + '/e2', 'f');
said('rmdirSync(file, {recursive: true})', () => fs.rmdirSync(root + '/e2', { recursive: true }));
said('rmdirSync(file, {force: true})', () => fs.rmdirSync(root + '/e2', { force: true }));

// --- a listing: its options before its path
said('readdirSync({}, 42)', () => fs.readdirSync({}, 42));
said('readdirSync({}, "zz")', () => fs.readdirSync({}, 'zz'));
said('readdirSync(absent, 42)', () => fs.readdirSync(missing, 42));
said('readdirSync(absent, "zz")', () => fs.readdirSync(missing, 'zz'));
said('readdirSync(absent, {recursive: 0})', () => fs.readdirSync(missing, { recursive: 0 }));
said('readdirSync(absent, {recursive: "yes"})', () => fs.readdirSync(missing, { recursive: 'yes' }));
said('readdirSync(absent, {recursive: null})', () => fs.readdirSync(missing, { recursive: null }));
said('readdirSync(absent, {recursive: true})', () => fs.readdirSync(missing, { recursive: true }));
fact('readdirSync(d)', () => fs.readdirSync(root + '/d'));
fact('readdirSync(d, {recursive: true})', () => fs.readdirSync(root + '/d', { recursive: true }));
fact('readdirSync(d, {recursive: false})', () => fs.readdirSync(root + '/d', { recursive: false }));
fact('readdirSync(d, {withFileTypes: false})', () => fs.readdirSync(root + '/d', { withFileTypes: false }));
fact('readdirSync(d, {withFileTypes: null})', () => fs.readdirSync(root + '/d', { withFileTypes: null }));
fact('readdirSync(d, {withFileTypes: true})[0].isFile()', () => fs.readdirSync(root + '/d', { withFileTypes: true })[0].isFile());
fact('readdirSync(d, {withFileTypes: true})[0].name', () => fs.readdirSync(root + '/d', { withFileTypes: true })[0].name);
fact('readdirSync(d, {withFileTypes: true, encoding: "hex"})[0].name', () => fs.readdirSync(root + '/d', { withFileTypes: true, encoding: 'hex' })[0].name);
fact('readdirSync(d, "buffer") names in bytes', () => textOf(fs.readdirSync(root + '/d', 'buffer')[0]) === 'x');
fs.mkdirSync(root + '/tree'); fs.mkdirSync(root + '/tree/b'); fs.writeFileSync(root + '/tree/a', 'a'); fs.writeFileSync(root + '/tree/b/c', 'c');
fact('readdirSync(tree, {recursive: true})', () => fs.readdirSync(root + '/tree', { recursive: true }));

// --- a stat's options are read, never checked, save for what is truthy
fact('statSync(absent, {throwIfNoEntry: false})', () => fs.statSync(missing, { throwIfNoEntry: false }));
fact('statSync(absent, {throwIfNoEntry: 0})', () => fs.statSync(missing, { throwIfNoEntry: 0 }));
fact('statSync(absent, {throwIfNoEntry: "yes"})', () => fs.statSync(missing, { throwIfNoEntry: 'yes' }));
fact('statSync(absent, {throwIfNoEntry: null})', () => fs.statSync(missing, { throwIfNoEntry: null }));
said('statSync(f, 42)', () => fs.statSync(root + '/f', 42));
said('statSync(f, "x")', () => fs.statSync(root + '/f', 'x'));
said('statSync(f, [])', () => fs.statSync(root + '/f', []));
said('statSync(f, {bigint: "yes"})', () => typeof fs.statSync(root + '/f', { bigint: 'yes' }).size);
said('statSync({}, {throwIfNoEntry: false})', () => fs.statSync({}, { throwIfNoEntry: false }));
fact('lstatSync(absent, {throwIfNoEntry: false})', () => fs.lstatSync(missing, { throwIfNoEntry: false }));
fact('lstatSync(absent, {throwIfNoEntry: "yes"})', () => fs.lstatSync(missing, { throwIfNoEntry: 'yes' }));
fact('lstatSync(absent, {throwIfNoEntry: 1})', () => fs.lstatSync(missing, { throwIfNoEntry: 1 }));
fact('lstatSync(absent, {throwIfNoEntry: {}})', () => fs.lstatSync(missing, { throwIfNoEntry: {} }));
said('lstatSync({}, {throwIfNoEntry: false})', () => fs.lstatSync({}, { throwIfNoEntry: false }));

// --- a real path is a string first: whatever it is given, it reads as text
said('realpathSync(3)', () => fs.realpathSync(3));
said('realpathSync(root + "/d")', () => fs.realpathSync(root + '/d'));
said('realpathSync([])', () => fs.realpathSync([]));
said('realpathSync(root, 42)', () => fs.realpathSync(root, 42));
said('realpathSync(root, "zz")', () => fs.realpathSync(root, 'zz'));
fact('realpathSync(root + "/d") is it', () => fs.realpathSync(root + '/d') === root + '/d');
fact('realpathSync(root + "/d/..") is the root', () => fs.realpathSync(root + '/d/..') === root);
said('realpathSync(root + "/absent/../d")', () => fs.realpathSync(root + '/absent/../d'));
fact('realpathSync(root + "/d", "buffer") is the bytes of it', () => textOf(fs.realpathSync(root + '/d', 'buffer')) === root + '/d');

// --- a truncate opens the file before it looks at the length
said('truncateSync(absent, "x")', () => fs.truncateSync(missing, 'x'));
said('truncateSync(absent, 1.5)', () => fs.truncateSync(missing, 1.5));
said('truncateSync({}, "x")', () => fs.truncateSync({}, 'x'));
said('truncateSync(f, null)', () => fs.truncateSync(root + '/f', null));
fs.writeFileSync(root + '/t', 'hello');
fact('truncateSync(t, -5) then size', () => { fs.truncateSync(root + '/t', -5); return fs.statSync(root + '/t').size; });
fs.writeFileSync(root + '/t', 'hello');
fact('truncateSync(t, 2147483648) is refused or not', () => { try { fs.truncateSync(root + '/t', 2147483648); return 'size ' + fs.statSync(root + '/t').size; } catch (e) { return report(e); } });
fs.writeFileSync(root + '/t', 'hello');
fact('truncateSync(t, 1e20) is refused or not', () => { try { fs.truncateSync(root + '/t', 1e20); return 'size ' + fs.statSync(root + '/t').size; } catch (e) { return report(e); } });

// --- a link: its type before either path
said('symlinkSync("t", root + "/l1", "x")', () => fs.symlinkSync('t', root + '/l1', 'x'));
said('symlinkSync(42, root + "/l1", "x")', () => fs.symlinkSync(42, root + '/l1', 'x'));
said('symlinkSync(42, root + "/l1")', () => fs.symlinkSync(42, root + '/l1'));
said('symlinkSync("t", 42)', () => fs.symlinkSync('t', 42));
said('symlinkSync("t", root + "/l1", "")', () => fs.symlinkSync('t', root + '/l1', ''));
said('symlinkSync("t", root + "/l1", "filex")', () => fs.symlinkSync('t', root + '/l1', 'filex'));
said('symlinkSync("t", root + "/l1", true)', () => fs.symlinkSync('t', root + '/l1', true));
fact('symlinkSync(f, l2, "dir")', () => fs.symlinkSync(root + '/f', root + '/l2', 'dir'));
fact('readlinkSync(l2) is what it was given', () => fs.readlinkSync(root + '/l2') === root + '/f');
fact('symlinkSync(f, l3, "junction")', () => fs.symlinkSync(root + '/f', root + '/l3', 'junction'));
fact('readlinkSync(l3) is what it was given', () => fs.readlinkSync(root + '/l3') === root + '/f');
fact('symlinkSync(f, l4, null)', () => fs.symlinkSync(root + '/f', root + '/l4', null));
said('linkSync(42, root + "/h1")', () => fs.linkSync(42, root + '/h1'));
said('linkSync(f, 42)', () => fs.linkSync(root + '/f', 42));
said('linkSync({}, root + "/h1")', () => fs.linkSync({}, root + '/h1'));

// --- the other path-only calls
said('accessSync(f, "x")', () => fs.accessSync(root + '/f', 'x'));
said('accessSync(f, 1.5)', () => fs.accessSync(root + '/f', 1.5));
said('accessSync(f, undefined)', () => fs.accessSync(root + '/f', undefined));
said('accessSync(f, null)', () => fs.accessSync(root + '/f', null));
said('accessSync(f, 8)', () => fs.accessSync(root + '/f', 8));
said('accessSync(f, -1)', () => fs.accessSync(root + '/f', -1));
said('accessSync(f, true)', () => fs.accessSync(root + '/f', true));
said('accessSync({}, 0)', () => fs.accessSync({}, 0));
said('accessSync(f, 7)', () => fs.accessSync(root + '/f', 7));
said('chmodSync(f, undefined)', () => fs.chmodSync(root + '/f', undefined));
said('chmodSync(f, null)', () => fs.chmodSync(root + '/f', null));
said('chmodSync(f, "x")', () => fs.chmodSync(root + '/f', 'x'));
said('chmodSync({}, "x")', () => fs.chmodSync({}, 'x'));
fact('chmodSync(f, "640") then mode', () => { fs.chmodSync(root + '/f', '640'); return fs.statSync(root + '/f').mode & 0o777; });
said('chownSync(f, undefined, 0)', () => fs.chownSync(root + '/f', undefined, 0));
said('chownSync(f, 0, undefined)', () => fs.chownSync(root + '/f', 0, undefined));
said('chownSync(f, 0.5, "x")', () => fs.chownSync(root + '/f', 0.5, 'x'));
said('chownSync(f, 0, 0.5)', () => fs.chownSync(root + '/f', 0, 0.5));
said('chownSync(f, -1, -2)', () => fs.chownSync(root + '/f', -1, -2));
said('chownSync(f, -2, -1)', () => fs.chownSync(root + '/f', -2, -1));
said('chownSync(f, 4294967296, 0)', () => fs.chownSync(root + '/f', 4294967296, 0));
said('chownSync({}, "x", "x")', () => fs.chownSync({}, 'x', 'x'));
// a number beyond what the message's range names is shown as the number the script gave
said('chownSync(f, 68719476735, 0)', () => fs.chownSync(root + '/f', 68719476735, 0));
said('chownSync(f, 1e21, 0)', () => fs.chownSync(root + '/f', 1e21, 0));
said('chownSync(f, 0, 68719476735)', () => fs.chownSync(root + '/f', 0, 68719476735));
said('closeSync(1e21)', () => fs.closeSync(1e21));
said('closeSync(68719476735)', () => fs.closeSync(68719476735));
if (modernNode) { said('fstatSync(1e21)', () => fs.fstatSync(1e21)); }
said('readFileSync(absent, {flag: 1e21})', () => fs.readFileSync(missing, { flag: 1e21 }));
said('readFileSync(absent, {flag: 68719476735})', () => fs.readFileSync(missing, { flag: 68719476735 }));
said('lchownSync(f, "x", 0)', () => fs.lchownSync(root + '/f', 'x', 0));
said('unlinkSync({})', () => fs.unlinkSync({}));
said('renameSync({}, "x")', () => fs.renameSync({}, 'x'));
said('renameSync(f, {})', () => fs.renameSync(root + '/f', {}));
said('mkdtempSync(42)', () => fs.mkdtempSync(42));
said('mkdtempSync(root + "/mk", 42)', () => fs.mkdtempSync(root + '/mk', 42));
said('mkdtempSync(root + "/mk", "zz")', () => fs.mkdtempSync(root + '/mk', 'zz'));
fact('mkdtempSync(root + "/mk") starts with it', () => fs.mkdtempSync(root + '/mk').length > (root + '/mk').length);
fact('mkdtempSync(root + "/mk", "buffer") is six characters longer', () => fs.mkdtempSync(root + '/mk', 'buffer').length === (root + '/mk').length + 6);
said('readlinkSync(42)', () => fs.readlinkSync(42));
said('readlinkSync(l2, 42)', () => fs.readlinkSync(root + '/l2', 42));
said('readlinkSync(l2, "zz")', () => fs.readlinkSync(root + '/l2', 'zz'));
fact('readlinkSync(l2, "hex") is the hex of it', () => { fs.writeFileSync(root + '/decoded', fs.readlinkSync(root + '/l2', 'hex'), 'hex'); return fs.readFileSync(root + '/decoded', 'utf8') === root + '/f'; });
fact('readlinkSync(l2, "buffer") is the bytes of it', () => textOf(fs.readlinkSync(root + '/l2', 'buffer')) === root + '/f');
said('statfsSync(42)', () => fs.statfsSync(42));
said('copyFileSync({}, dest, "x")', () => fs.copyFileSync({}, root + '/c', 'x'));
said('copyFileSync(f, {}, "x")', () => fs.copyFileSync(root + '/f', {}, 'x'));
said('copyFileSync(f, c, "x")', () => fs.copyFileSync(root + '/f', root + '/c', 'x'));
said('copyFileSync(f, c, 1.5)', () => fs.copyFileSync(root + '/f', root + '/c', 1.5));
said('copyFileSync(f, c, -1)', () => fs.copyFileSync(root + '/f', root + '/c', -1));
said('copyFileSync(f, c, null)', () => fs.copyFileSync(root + '/f', root + '/c', null));
said('copyFileSync(f, c, "1")', () => fs.copyFileSync(root + '/f', root + '/c', '1'));
said('copyFileSync(f, c, 3)', () => fs.copyFileSync(root + '/f', root + '/c', 3));
said('copyFileSync(f, c, 4)', () => fs.copyFileSync(root + '/f', root + '/c', 4));
said('copyFileSync(f, c, 2147483648)', () => fs.copyFileSync(root + '/f', root + '/c', 2147483648));
said('copyFileSync(f, c, true)', () => fs.copyFileSync(root + '/f', root + '/c', true));
said('copyFileSync(absent, c, null)', () => fs.copyFileSync(missing, root + '/c', null));

// --- a time: seconds, a fraction of them, a date, or a text that reads as a number
var t = root + '/t';
fs.writeFileSync(t, 'hello');
said('utimesSync({}, "x", 1)', () => fs.utimesSync({}, 'x', 1));
said('utimesSync(t, "x", "y")', () => fs.utimesSync(t, 'x', 'y'));
said('utimesSync(t, 1, "x")', () => fs.utimesSync(t, 1, 'x'));
said('utimesSync(t, true, 1)', () => fs.utimesSync(t, true, 1));
said('utimesSync(t, [], 1)', () => fs.utimesSync(t, [], 1));
said('utimesSync(t, {}, 1)', () => fs.utimesSync(t, {}, 1));
said('utimesSync(t, undefined, 1)', () => fs.utimesSync(t, undefined, 1));
said('utimesSync(t, function () {}, 1)', () => fs.utimesSync(t, function () {}, 1));
said('utimesSync(t, "NaN", 1)', () => fs.utimesSync(t, 'NaN', 1));
said('utimesSync(t, " 5 ", 1)', () => fs.utimesSync(t, ' 5 ', 1));
said('utimesSync(t, "Infinity", 1)', () => fs.utimesSync(t, 'Infinity', 1));
said('utimesSync(t, 1e17, 1)', () => fs.utimesSync(t, 1e17, 1));
said('utimesSync(t, 253402300800, 1)', () => fs.utimesSync(t, 253402300800, 1));
fs.writeFileSync(t, 'hello');
said('utimesSync(t, new Date(NaN), 1)', () => fs.utimesSync(t, new Date(NaN), 1));
// a time far beyond what a filesystem keeps: what it answers is compared, never expected
fact('utimesSync(t, 1e17, 1e17), then mtimeMs', () => { fs.utimesSync(t, 1e17, 1e17); return fs.statSync(t).mtimeMs; });
fs.writeFileSync(t, 'hello');
var when = new Date(NaN);
said('utimesSync(t, a date out of range (1e17 ms), 1)', () => fs.utimesSync(t, new Date(1e17), 1));
fact('utimesSync(t, -1, -1) sets now', () => { var before = Date.now(); fs.utimesSync(t, -1, -1); var after = Date.now(); var at = fs.statSync(t).mtimeMs; return at >= before - 1000 && at <= after + 1000; });
fact('utimesSync(t, "", "") then mtimeMs', () => { fs.utimesSync(t, '', ''); return fs.statSync(t).mtimeMs; });
fact('utimesSync(t, " ", " ") then mtimeMs', () => { fs.utimesSync(t, ' ', ' '); return fs.statSync(t).mtimeMs; });
fact('utimesSync(t, "0x10", "1e3") then mtimeMs, atimeMs', () => { fs.utimesSync(t, '0x10', '1e3'); return fs.statSync(t).mtimeMs + ' ' + fs.statSync(t).atimeMs; });
fact('utimesSync(t, 12345.5, 54321.25) then mtimeMs, atimeMs', () => { fs.utimesSync(t, 12345.5, 54321.25); return fs.statSync(t).mtimeMs + ' ' + fs.statSync(t).atimeMs; });
fact('utimesSync(t, 0.0000005, 0.00000025) keeps the fraction of a millisecond', () => { fs.utimesSync(t, 0.0000005, 0.00000025); return fs.statSync(t).mtimeMs + ' ' + fs.statSync(t).atimeMs; });
out('a plain Stats has no nanosecond fields: ' + (fs.statSync(t).mtimeNs === undefined && fs.statSync(t).atimeNs === undefined));
fact('utimesSync(t, "12345.5", "54321") then mtimeMs, atimeMs', () => { fs.utimesSync(t, '12345.5', '54321'); return fs.statSync(t).mtimeMs + ' ' + fs.statSync(t).atimeMs; });
fact('utimesSync(t, new Date(981173106000), same) then mtimeMs', () => { var d = new Date(981173106000); fs.utimesSync(t, d, d); return fs.statSync(t).mtimeMs; });
fact('utimesSync(t, "981173106000", same) reads as seconds', () => { fs.utimesSync(t, '981173106000', '981173106000'); return fs.statSync(t).mtimeMs; });
said('lutimesSync(t, "x", 1)', () => fs.lutimesSync(t, 'x', 1));

// --- a descriptor's own calls check their other arguments first
var fd = fs.openSync(t, 'r+');
said('fchmodSync(1.5, "x")', () => fs.fchmodSync(1.5, 'x'));
said('fchmodSync(1.5, 384)', () => fs.fchmodSync(1.5, 384));
said('fchmodSync(fd, null)', () => fs.fchmodSync(fd, null));
said('fchmodSync(fd, undefined)', () => fs.fchmodSync(fd, undefined));
said('fchmodSync(fd, true)', () => fs.fchmodSync(fd, true));
said('fchmodSync(fd, "640")', () => fs.fchmodSync(fd, '640'));
said('fchownSync(1.5, "x", 0)', () => fs.fchownSync(1.5, 'x', 0));
said('fchownSync(1.5, 0, 0)', () => fs.fchownSync(1.5, 0, 0));
said('fchownSync(fd, -2, 0)', () => fs.fchownSync(fd, -2, 0));
said('ftruncateSync(fd, "x")', () => fs.ftruncateSync(fd, 'x'));
said('ftruncateSync(fd, null)', () => fs.ftruncateSync(fd, null));
said('ftruncateSync(fd, 1.5)', () => fs.ftruncateSync(fd, 1.5));
said('ftruncateSync(fd, undefined)', () => fs.ftruncateSync(fd, undefined));
fs.writeFileSync(t, 'hello');
fact('ftruncateSync(fd, -5) then size', () => { fs.ftruncateSync(fd, -5); return fs.statSync(t).size; });
said('futimesSync(fd, "x", 1)', () => fs.futimesSync(fd, 'x', 1));
said('futimesSync(fd, 1, "x")', () => fs.futimesSync(fd, 1, 'x'));
said('futimesSync(1.5, "x", 1)', () => fs.futimesSync(1.5, 'x', 1));
said('futimesSync(1.5, 1, 1)', () => fs.futimesSync(1.5, 1, 1));
said('closeSync(-1)', () => fs.closeSync(-1));
said('closeSync(2147483648)', () => fs.closeSync(2147483648));
said('closeSync(-2147483648)', () => fs.closeSync(-2147483648));
said('closeSync(-2147483649)', () => fs.closeSync(-2147483649));
if (modernNode) { said('fstatSync(1.5)', () => fs.fstatSync(1.5)); }
said('fstatSync(999)', () => fs.fstatSync(999));
said('fdatasyncSync(1.5)', () => fs.fdatasyncSync(1.5));
said('fsyncSync("x")', () => fs.fsyncSync('x'));
fs.closeSync(fd);
