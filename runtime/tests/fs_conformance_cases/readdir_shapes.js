// Directory listings: the names (sorted — Node promises no order),
// the Dirents, the recursive walk, and a file under the call.
fs.mkdirSync(root + '/walk', {recursive: true});
fs.writeFileSync(root + '/walk/one.txt', '1');
fs.writeFileSync(root + '/walk/two.txt', '2');
fs.mkdirSync(root + '/walk/sub');
fs.writeFileSync(root + '/walk/sub/deep.txt', '3');
var plain = fs.readdirSync(root + '/walk');
plain.sort();
out(plain.join(','));
var typed = fs.readdirSync(root + '/walk', {withFileTypes: true});
var names = [];
for (var i = 0; i < typed.length; i++) { names.push(typed[i].name + ':' + typed[i].isFile() + ':' + typed[i].isDirectory()); }
names.sort();
out(names.join(','));
var below = fs.readdirSync(root + '/walk', {recursive: true});
below.sort();
out(below.join(','));
// (a recursive Dirent's `path` is version-divergent — node 18 the
// parent, node 22 the entry's own whole path — and is not printed;
// the name is the stable part)
var deep = fs.readdirSync(root + '/walk', {recursive: true, withFileTypes: true});
var shown = [];
for (var j = 0; j < deep.length; j++) { shown.push(deep[j].name); }
shown.sort();
out(shown.join(','));
// a file under the call: ENOTDIR, its own shape
try { fs.readdirSync(root + '/walk/one.txt'); out('no-throw'); }
catch (e) { out(e.code + ' ' + e.errno + ' ' + e.syscall); }
