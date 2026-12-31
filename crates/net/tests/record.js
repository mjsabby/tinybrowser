// Records what Node makes of URLs: node record.js > urls.txt
const bases = ['http://user:pw@host:8080/a/b/c?q=1#f', 'file:///C:/x/y.html', 'file:///home/me/index.html', 'data:text/plain,hi', 'app://main/start/page', 'https://example.org'];
const refs = ['', '#', '#x y', '?', "?a=b c'd\"<>", 'x', './x', '../x', '../../../x', '/x/./y/../z', '//other/p', '///p', '\\x\\y', 'x\\y', 'http:x', 'http:/x', 'http://x', 'https:x', 'HTTPS://EXAMPLE.com:443/', 'http://a:80', 'http://a:81', 'http://a:0', 'http://a:99999/', 'http://a:x/', 'http://a b/', 'http://%41.com', 'http://münchen.de/ä?ö#ü', 'http://例え.テスト/', 'http://faß.de', 'http://a%zz/', 'http://1.2.3', 'http://0x7f.1', 'http://256.1.1.1', 'http://017700000001', 'http://1.2.3.4.5', 'http://1.2.3.4.', 'http://a.1b', 'http://[::1]:80/', 'http://[1:0:0:2:0:0:0:3]/', 'http://[::ffff:1.2.3.4]/', 'http://[1:2', 'http://u:p@h/', 'http://u@h', 'http://u:@h', 'http://@h', 'http://u:p@', 'http://a@b@c/', 'http://', 'http:///x', 'file:x', 'file:/x', 'file:///x/../..', 'file://host/share/x', 'file://localhost/x', 'file:///C|/a/../../b', 'file:C:/z', '/C:/../q', 'C:/x', 'data:,a b ', 'data:text/html,<b>#x', 'data:a?b c', 'app://x', 'app://x/', 'app://x?q', 'app:/x/../y', 'app:x/../y', 'app://a b/', 'app://h:80/x', 'app:///x', 'app://H/x', 'mailto:a@b.c', 'javascript:alert(1)', 'blob:http://h/id', 'about:blank', ' \thttp://a/\nb ', 'http://a/%2e%2E/x/%2e/y', 'http://a/a%20b c{}|`"', 'http://a/..//b/', 'http://a//b', '/..//x', 'a:b', '1:b', 'x?/../y', '?#', 'x#a?b', 'http://a/é%', 'ws://x:80', 'wss://x:443/', 'ftp://x:21/', 'http://a?b', 'http://a#b', 'http://a.b./', '..', '.', './', '../', '/..', '%2e%2e/x', 'http://ＥＸ.com', 'http://-a_b/', 'app:/.//x', 'http://a|b/', 'x|y', "'x'"];
const out = [];
const esc = s => JSON.stringify(s).slice(1, -1).replace(/\\"/g, '"');
for (const r of refs) for (const b of [null, ...bases]) {
  if (!b && !/^\s*[a-z][^:]*:/i.test(r)) continue;
  let u; try { u = new URL(r, b ?? undefined); } catch {}
  // Here Node does not follow the standard.
  if (b?.startsWith('data') && /[?x]#/.test(r) || r === '/..' && b?.startsWith('app')) continue;
  out.push([b ?? '-', esc(r), u ? u.href : 'fail', u ? u.origin : ''].join(' | '));
}
const sets = ['protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'];
const values = ['', 'x', 'https', 'https:', 'http', 'file', 'app', 'a b', 'h:81', 'h:81x', ':81', '99', '99999', '7x', 'x7', '80', '/a/../b?c#d', '?q#r', '#r?q', 'ü', 'a/b', '1.2', '[::1]:5'];
for (const b of [bases[0], bases[2], bases[3], bases[4]]) for (const s of sets) for (const v of values) {
  if (s === 'port' && /^[^\d]/.test(v) || s === 'host' && v === ':81') continue;
  const u = new URL(b); u[s] = v;
  out.push(['=' + s, b, esc(v), u.href].join(' | '));
}
for (const q of ['', 'a', 'a=b&c=d', 'a=1&a=2', 'a+b=%20c%2B', '=x', 'a==b', '&&a&', 'ü=€', "a=!'()~*-._", '%zz=%4', 'a=%ff']) {
  const p = new URLSearchParams(q);
  out.push(['&', q, esc(JSON.stringify([...p])), p.toString()].join(' | '));
}
console.log(out.join('\n'));
