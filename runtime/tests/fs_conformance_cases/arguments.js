// How Node checks an argument: for every argument of the surface, what
// it says to a value it cannot take — the code, and the message, which
// names the value as Node shows it. Measured on node 24, and printed in
// full: none of these messages carries a path.
// a message's wording is node-20+'s (the invalid-encoding one is
// inverted on node 18, and a function's name is shown differently);
// before node 20 the code, the errno and the syscall are the
// version-stable part
var say = function (label, action) {
  try { action(); out(label + ' => ok'); }
  catch (e) {
    // an argument error's message names no path: printed whole. A file
    // error's names its scratch directory: only what is the same.
    var said = e.code + ' | errno=' + e.errno + ' | syscall=' + e.syscall;
    // an argument error carries neither an errno nor a syscall; a file error carries both
    var argumentError = e.errno === undefined && e.syscall === undefined;
    out(label + ' => ' + (argumentError && modernNode ? said + ' | ' + e.message : said));
  }
};
fs.writeFileSync(root + '/f', 'hello');
fs.mkdirSync(root + '/d');
// the path
say('readFileSync()', () => fs.readFileSync());
say('readFileSync(undefined)', () => fs.readFileSync(undefined));
say('readFileSync(null)', () => fs.readFileSync(null));
say('readFileSync({})', () => fs.readFileSync({}));
say('readFileSync([])', () => fs.readFileSync([]));
say('readFileSync(true)', () => fs.readFileSync(true));
say('readFileSync(function named () {})', () => fs.readFileSync(function named () {}));
say('readFileSync(() => 1)', () => fs.readFileSync(() => 1));
say('readFileSync(new Date())', () => fs.readFileSync(new Date()));
say('readFileSync(1.5)', () => fs.readFileSync(1.5));
say('readFileSync(Infinity)', () => fs.readFileSync(Infinity));
say('statSync(42)', () => fs.statSync(42));
say('mkdirSync(42)', () => fs.mkdirSync(42));
say('readdirSync(42)', () => fs.readdirSync(42));
say('unlinkSync()', () => fs.unlinkSync());
say('renameSync(f)', () => fs.renameSync(root + '/f'));
say('symlinkSync("t")', () => fs.symlinkSync('t'));
say('linkSync("a")', () => fs.linkSync('a'));
say('copyFileSync(f)', () => fs.copyFileSync(root + '/f'));
say('existsSync(42)', () => fs.existsSync(42));
say('existsSync()', () => fs.existsSync());
say('existsSync({})', () => fs.existsSync({}));
// the options argument
say('readFileSync(f, 42)', () => fs.readFileSync(root + '/f', 42));
say('readFileSync(f, true)', () => fs.readFileSync(root + '/f', true));
say('readdirSync(d, 42)', () => fs.readdirSync(root + '/d', 42));
say('writeFileSync(f, "x", 42)', () => fs.writeFileSync(root + '/f', 'x', 42));
say('writeFileSync(f, "x", true)', () => fs.writeFileSync(root + '/f', 'x', true));
say('readFileSync(f, null).length', () => fs.readFileSync(root + '/f', null).length);
say('readdirSync(d, null).length', () => fs.readdirSync(root + '/d', null).length);
// the encoding
say('readFileSync(f, "bogus")', () => fs.readFileSync(root + '/f', 'bogus'));
say('readFileSync(f, "42")', () => fs.readFileSync(root + '/f', '42'));
say('readFileSync(f, {encoding: 42})', () => fs.readFileSync(root + '/f', { encoding: 42 }));
say('readFileSync(f, {encoding: 1.5})', () => fs.readFileSync(root + '/f', { encoding: 1.5 }));
say('readFileSync(f, {encoding: {}})', () => fs.readFileSync(root + '/f', { encoding: {} }));
say('writeFileSync(f, "hi", "bogus")', () => fs.writeFileSync(root + '/hi', 'hi', 'bogus'));
say('readdirSync(d, "bogus")', () => fs.readdirSync(root + '/d', 'bogus'));
// the flags
say('openSync(f, 1.5)', () => fs.openSync(root + '/f', 1.5));
say('openSync(f, -0.5)', () => fs.openSync(root + '/f', -0.5));
say('openSync(f, NaN)', () => fs.openSync(root + '/f', NaN));
say('openSync(f, Infinity)', () => fs.openSync(root + '/f', Infinity));
// node before 20 aborts its process on a flag at or past 2^31 (an
// assertion in its C++); node 20+ validates. The lines compare only
// where node lives through them
if (modernNode) {
  say('openSync(f, 2147483648)', () => fs.openSync(root + '/f', 2147483648));
  say('openSync(f, -2147483649)', () => fs.openSync(root + '/f', -2147483649));
}
say('openSync(f, 1e10)', () => fs.openSync(root + '/f', 1e10));
say('openSync(f, true)', () => fs.openSync(root + '/f', true));
say('openSync(f, {})', () => fs.openSync(root + '/f', {}));
say('openSync(f, [])', () => fs.openSync(root + '/f', []));
say('openSync(f, [1])', () => fs.openSync(root + '/f', [1]));
say('openSync(f, {flag: "z"})', () => fs.openSync(root + '/f', { flag: 'z' }));
say("openSync(f, 'zz')", () => fs.openSync(root + '/f', 'zz'));
say('openSync(f, "x")', () => fs.openSync(root + '/f', 'x'));
say('openSync(f, "")', () => fs.openSync(root + '/f', ''));
say('readFileSync(f, {flag: 1.5})', () => fs.readFileSync(root + '/f', { flag: 1.5 }));
say('readFileSync(f, {flag: true})', () => fs.readFileSync(root + '/f', { flag: true }));
say('writeFileSync(f, "x", {flag: "zz"})', () => fs.writeFileSync(root + '/f', 'x', { flag: 'zz' }));
say('writeFileSync(f, "x", {flag: 1.5})', () => fs.writeFileSync(root + '/f', 'x', { flag: 1.5 }));
// booleans the options must name as booleans
say('mkdirSync(deep/x, {recursive: 0})', () => fs.mkdirSync(root + '/deep/x', { recursive: 0 }));
say('mkdirSync(deep/x, {recursive: 1})', () => fs.mkdirSync(root + '/deep/x', { recursive: 1 }));
say('mkdirSync(deep/x, {recursive: "yes"})', () => fs.mkdirSync(root + '/deep/x', { recursive: 'yes' }));
say('mkdirSync(deep/x, {recursive: []})', () => fs.mkdirSync(root + '/deep/x', { recursive: [] }));
say('mkdirSync(deep/x, {recursive: {}})', () => fs.mkdirSync(root + '/deep/x', { recursive: {} }));
say('mkdirSync(deep/x, {recursive: null})', () => fs.mkdirSync(root + '/deep/x', { recursive: null }));
say('mkdirSync(deep/x, {recursive: true})', () => fs.mkdirSync(root + '/deep/x', { recursive: true }));
say('rmSync(missing, {force: 0})', () => fs.rmSync(root + '/nope', { force: 0 }));
say('rmSync(missing, {force: "no"})', () => fs.rmSync(root + '/nope', { force: 'no' }));
say('rmSync(missing, {force: false})', () => fs.rmSync(root + '/nope', { force: false }));
say('rmdirSync(d, {recursive: "yes"})', () => fs.rmdirSync(root + '/d', { recursive: 'yes' }));
say('readdirSync(d, {recursive: "yes"})', () => fs.readdirSync(root + '/d', { recursive: 'yes' }));
say('readdirSync(d, {withFileTypes: 1}) is an empty list', () => fs.readdirSync(root + '/d', { withFileTypes: 1 }).length);
say('readdirSync(d, {withFileTypes: []}) is an empty list', () => fs.readdirSync(root + '/d', { withFileTypes: [] }).length);
say('readdirSync(d, {withFileTypes: "yes"}) is an empty list', () => fs.readdirSync(root + '/d', { withFileTypes: 'yes' }).length);
say('cpSync(f, copy, {dereference: "yes"})', () => fs.cpSync(root + '/f', root + '/c1', { dereference: 'yes' }));
say('cpSync(f, copy, {force: "no"})', () => fs.cpSync(root + '/f', root + '/c2', { force: 'no' }));
// modes. node before 20 asserts in its C++ on a mode that is not an
// integer (strings, 1.5, null, past 2^31 — `Open`'s `IsInt32`
// check); node 20+ validates. The lines compare only where node
// lives through them
if (modernNode) {
  say('openSync(m1, "w", "0o644")', () => fs.openSync(root + '/m1', 'w', '0o644'));
  say('openSync(m2, "w", "644") mode', () => { fs.closeSync(fs.openSync(root + '/m2', 'w', '644')); out('   mode ' + (fs.statSync(root + '/m2').mode & 0o777).toString(8)); });
  say('openSync(m3, "w", 1.5)', () => fs.openSync(root + '/m3', 'w', 1.5));
  say('openSync(m4, "w", 4294967296)', () => fs.openSync(root + '/m4', 'w', 4294967296));
  say('openSync(m5, "w", -1)', () => fs.openSync(root + '/m5', 'w', -1));
  say('openSync(m6, "w", "x")', () => fs.openSync(root + '/m6', 'w', 'x'));
  say('openSync(m7, "w", "")', () => fs.openSync(root + '/m7', 'w', ''));
  say('openSync(m8, "w", "8")', () => fs.openSync(root + '/m8', 'w', '8'));
  say('openSync(m9, "w", true)', () => fs.openSync(root + '/m9', 'w', true));
  say('openSync(m10, "w", null)', () => { fs.closeSync(fs.openSync(root + '/m10', 'w', null)); out('   mode ' + (fs.statSync(root + '/m10').mode & 0o777).toString(8)); });
}
say('chmodSync(f, "0640") mode', () => { fs.chmodSync(root + '/f', '0640'); out('   mode ' + (fs.statSync(root + '/f').mode & 0o777).toString(8)); });
say('chmodSync(f, "0o640")', () => fs.chmodSync(root + '/f', '0o640'));
say('chmodSync(f, true)', () => fs.chmodSync(root + '/f', true));
say('chmodSync(f, -1)', () => fs.chmodSync(root + '/f', -1));
say('chmodSync(f)', () => fs.chmodSync(root + '/f'));
say('mkdirSync(md, "0o700")', () => fs.mkdirSync(root + '/md', '0o700'));
say('mkdirSync(md2, "700") mode', () => { fs.mkdirSync(root + '/md2', '700'); out('   mode ' + (fs.statSync(root + '/md2').mode & 0o777).toString(8)); });
say('mkdirSync(md3, {mode: "0o700"})', () => fs.mkdirSync(root + '/md3', { mode: '0o700' }));
say('mkdirSync(md4, {mode: "700"}) mode', () => { fs.mkdirSync(root + '/md4', { mode: '700' }); out('   mode ' + (fs.statSync(root + '/md4').mode & 0o777).toString(8)); });
say('mkdirSync(md5, true)', () => fs.mkdirSync(root + '/md5', true));
say('writeFileSync(wm, "x", {mode: "0o600"})', () => fs.writeFileSync(root + '/wm', 'x', { mode: '0o600' }));
say('writeFileSync(wm2, "x", {mode: "600"}) mode', () => { fs.writeFileSync(root + '/wm2', 'x', { mode: '600' }); out('   mode ' + (fs.statSync(root + '/wm2').mode & 0o777).toString(8)); });
say('writeFileSync(wm3, "x", {mode: "x"})', () => fs.writeFileSync(root + '/wm3', 'x', { mode: 'x' }));
// descriptors, ids, lengths
say('closeSync()', () => fs.closeSync());
say('closeSync("x")', () => fs.closeSync('x'));
say('closeSync(1.5)', () => fs.closeSync(1.5));
say('closeSync(NaN)', () => fs.closeSync(NaN));
say('closeSync(null)', () => fs.closeSync(null));
say('closeSync(4294967296)', () => fs.closeSync(4294967296));
say('chownSync(f, "x", 0)', () => fs.chownSync(root + '/f', 'x', 0));
say('chownSync(f, 0.5, 0)', () => fs.chownSync(root + '/f', 0.5, 0));
say('chownSync(f, undefined, 0)', () => fs.chownSync(root + '/f', undefined, 0));
say('chownSync(f, null, 0)', () => fs.chownSync(root + '/f', null, 0));
say('chownSync(f, 0, "0")', () => fs.chownSync(root + '/f', 0, '0'));
say('chownSync(f, -5, 0)', () => fs.chownSync(root + '/f', -5, 0));
say('truncateSync(f, "x")', () => fs.truncateSync(root + '/f', 'x'));
say('truncateSync(f, null)', () => fs.truncateSync(root + '/f', null));
say('truncateSync(f, 1.5)', () => fs.truncateSync(root + '/f', 1.5));
say('truncateSync(f, undefined)', () => fs.truncateSync(root + '/f', undefined));
// the data of a write
say('writeFileSync()', () => fs.writeFileSync());
say('writeFileSync(f)', () => fs.writeFileSync(root + '/f'));
say('writeFileSync(f, 42)', () => fs.writeFileSync(root + '/f', 42));
say('writeFileSync(f, {})', () => fs.writeFileSync(root + '/f', {}));
say('writeFileSync(f, null)', () => fs.writeFileSync(root + '/f', null));
say('writeFileSync(f, true)', () => fs.writeFileSync(root + '/f', true));
say('appendFileSync(f, 42)', () => fs.appendFileSync(root + '/f', 42));
say('copyFileSync(f, f2, "x")', () => fs.copyFileSync(root + '/f', root + '/f2', 'x'));
// times
say('utimesSync(f, NaN, 1)', () => fs.utimesSync(root + '/f', NaN, 1));
say('utimesSync(f, Infinity, 1)', () => fs.utimesSync(root + '/f', Infinity, 1));
say('utimesSync(f, "x", 1)', () => fs.utimesSync(root + '/f', 'x', 1));
say('utimesSync(f, null, 1)', () => fs.utimesSync(root + '/f', null, 1));
say('utimesSync(f, {}, 1)', () => fs.utimesSync(root + '/f', {}, 1));
say('utimesSync(f, 12345.5, 54321.25)', () => { fs.utimesSync(root + '/f', 12345.5, 54321.25); var s = fs.statSync(root + '/f'); out('   atimeMs=' + s.atimeMs + ' mtimeMs=' + s.mtimeMs); });
say('utimesSync(f, Date(2001-02-03T04:05:06Z), same)', () => { var when = new Date(981173106000); fs.utimesSync(root + '/f', when, when); var s = fs.statSync(root + '/f'); out('   atimeMs=' + s.atimeMs + ' mtimeMs=' + s.mtimeMs); });
say('utimesSync(f, "12345.5", "54321")', () => { fs.utimesSync(root + '/f', '12345.5', '54321'); var s = fs.statSync(root + '/f'); out('   atimeMs=' + s.atimeMs + ' mtimeMs=' + s.mtimeMs); });
say('utimesSync(f)', () => fs.utimesSync(root + '/f'));
// readdir's encoding, and what counts for withFileTypes
fs.writeFileSync(root + '/d/xy', 'x');
say("readdirSync(d, 'hex')", () => fs.readdirSync(root + '/d', 'hex'));
say("readdirSync(d, {encoding: 'base64'})", () => fs.readdirSync(root + '/d', { encoding: 'base64' }));
say("readdirSync(d, {encoding: ''})", () => fs.readdirSync(root + '/d', { encoding: '' }));
say("readdirSync(d, {withFileTypes: true})[0].name", () => fs.readdirSync(root + '/d', { withFileTypes: true })[0].name);
say("readdirSync(d, {withFileTypes: 1})[0].isFile()", () => fs.readdirSync(root + '/d', { withFileTypes: 1 })[0].isFile());
// rmdir's recursive
say('rmdirSync(d, {recursive: true})', () => fs.rmdirSync(root + '/d', { recursive: true }));
say('rmdirSync(e, {recursive: 1})', () => { fs.mkdirSync(root + '/e'); fs.rmdirSync(root + '/e', { recursive: 1 }); });
say('rmdirSync(full, {recursive: true}) on a full one', () => { fs.mkdirSync(root + '/full'); fs.writeFileSync(root + '/full/x', 'x'); fs.rmdirSync(root + '/full', { recursive: true }); out('   gone: ' + (fs.existsSync(root + '/full') === false)); });
say('rmSync(missing)', () => fs.rmSync(root + '/nope'));
say('rmSync(missing, {recursive: true, force: false})', () => fs.rmSync(root + '/nope', { recursive: true, force: false }));
