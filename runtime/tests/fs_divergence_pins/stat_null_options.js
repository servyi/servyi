// statSync with null options: Node dies with its own TypeError reading
// `bigint` off null — the mirroring law carries the throw (fixed; the
// pin guards against Node changing its mind)
fs.writeFileSync(root + '/f', 'x');
try {
  fs.statSync(root + '/f', null);
  out('no-throw');
} catch (e) {
  out('threw ' + e.code + ' ' + JSON.stringify(e.message));
}
