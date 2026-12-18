// A link whose followed target is a directory, onto a link into that
// directory: the most up-to-date node refuses DIR_TO_NON_DIR — its
// checks stat the source followed, the destination as lstat sees it
// (measured on CI) — where node 18 answered ERR_FS_CP_EINVAL from its
// JavaScript link checks. The newest is the spec (ruled 2026-12-18),
// and this pin compares only where the node at hand is at it
// (requires-node-24+)
fs.mkdirSync(root + '/d/inner', { recursive: true });
fs.symlinkSync(root + '/d', root + '/ld');
fs.symlinkSync(root + '/d/inner', root + '/linner');
try { fs.cpSync(root + '/ld', root + '/linner', { recursive: true }); out('no-throw'); }
catch (e) { out(e.code + (nodeReportsCopyErrno ? ' ' + e.errno + ' ' + e.syscall + ' ' + (e.path === root + '/linner') : '')); }
