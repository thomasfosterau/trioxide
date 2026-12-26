const NAMES = [
  'href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash',
] as const;

function shown(url: string, base?: string): string {
  try {
    const it = new URL(url, base);
    return NAMES.map((name) => it[name]).join(' | ');
  } catch (error) {
    return (error as { code?: string }).code ?? String(error);
  }
}

export function main(): void {
  const urls = [
    'http://localhost:3000/', 'https://example.com/a/b.html?q=1&r=a%20b', 'http://example.com', 'http://example.com:80/',
    'https://example.com:80/x', 'https://example.com:443/x', 'http://example.com:/x', 'http://example.com:0/',
    'http://example.com:00080/', 'http://example.com:65535/', 'http://example.com:65536/', 'HTTP://EXAMPLE.com/A',
    'http://example.com/a/../b', 'http://example.com/a/./b', 'http://example.com/a/%2E%2e/b', 'http://example.com/.a/b.',
    'http://example.com/a?', 'http://example.com/a?#', 'http://example.com/a#b?c', 'http://example.com/?a?b=/../c',
    "http://example.com/it's?it's", 'http://example.com/a b?c d', 'http://example.com/é?é', 'http://example.com/a|b`d',
    'http://user:secret@example.com/', 'http://example.com\\a\\b', ' http://example.com/a ', 'http://exa\nmple.com/a',
    'http://127.0.0.1/', 'http://127.1/', 'http://1.2.3.256/', 'http://01.2.3.4/', 'http://0x7f.1/', 'http://1.2.3.4.5/',
    'http://a.1/', 'http://1.a/', 'http://a..b/', 'http://a.b./', 'http://.a/', 'http://-a-.b/', 'http://a--b.c/',
    'http://xn--mnchen-3ya.de/', 'http://münchen.de/', 'http://a_b.c/', 'http://[::1]:3000/a', 'http:///a', 'http://',
    'http:/a.b/c', 'ftp://example.com/a', 'file:///a/b', 'data:text/plain,a', '/a', '//example.org/a', '',
  ];
  for (const url of urls) console.log(url, '=>', shown(url));
  const bases = [
    'http://localhost:3000/', 'https://example.com/a/b?c=d', 'http://example.com', 'http://user@example.com/a/', 'mailto:a',
  ];
  for (const base of bases) {
    for (const url of ['/x', '/', '/x/../y?z', '//other.org/x', '/\\other.org/x', 'x', '?x', '#x', '', '/a b', 'http://a.b/c']) {
      console.log(base, url, '=>', shown(url, base));
    }
  }

  const url = new URL('http://localhost:3000/a/b?x=1&y=2');
  url.searchParams.append('z', '3 4');
  url.pathname = '/c d';
  url.port = '80';
  url.hash = 'end';
  console.log(url.href, url.origin, url.search, [...url.searchParams].join(';'));
  console.log(JSON.stringify(new URL(url)), URL.canParse('http://a/'), URL.canParse('http://a b/'));
}
