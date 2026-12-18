// The flags Node takes, spelled as Node spells them, and what it says
// to every other string. A read flag on a file that is not there is
// ENOENT: the flag was taken. A refused one is ERR_INVALID_ARG_VALUE.
var spellings = ['r', 'rs', 'sr', 'r+', 'rs+', 'sr+', 'w', 'wx', 'xw', 'w+', 'wx+', 'xw+',
                 'a', 'ax', 'xa', 'a+', 'ax+', 'xa+', 'as', 'sa', 'as+', 'sa+',
                 'w+x', 'rx', 'z', 'x', '+', '', 'R', 'r++', 'rw'];
for (var i = 0; i < spellings.length; i++) {
  var flag = spellings[i];
  try { fs.closeSync(fs.openSync(root + '/new-' + i, flag)); out(flag + ' ok'); }
  catch (e) { out(flag + ' ' + e.code); }
}
// a number of O_* bits, and one out of the kernel's range
try { fs.closeSync(fs.openSync(root + '/bits', 64 + 1 + 128)); out('bits ok'); }
catch (e) { out('bits ' + e.code); }
try { fs.openSync(root + '/bits', 4294967296); out('no-throw'); }
catch (e) { out('range ' + e.code); }
// nothing named is r; a value that is neither a string nor a number is
// refused (its message is Node's own inspection of the value, printed
// nowhere here)
try { fs.closeSync(fs.openSync(root + '/bits', null)); out('null ok'); }
catch (e) { out('null ' + e.code); }
try { fs.openSync(root + '/bits', true); out('no-throw'); }
catch (e) { out('true ' + e.code); }
try { fs.openSync(root + '/bits', {}); out('no-throw'); }
catch (e) { out('object ' + e.code); }
// the flag option of the read and write calls is checked the same way
try { fs.writeFileSync(root + '/wf', 'x', {flag: 'zz'}); out('no-throw'); }
catch (e) { out('write flag ' + e.code); }
try { fs.writeFileSync(root + '/wf', 'x', {flag: 'wx'}); out('no-throw'); }
catch (e) { out('write wx ' + e.code); }
fs.writeFileSync(root + '/wf2', 'x', {flag: 'xw'});
out('write xw ok');
try { fs.readFileSync(root + '/wf', {flag: 'q'}); out('no-throw'); }
catch (e) { out('read flag ' + e.code); }
