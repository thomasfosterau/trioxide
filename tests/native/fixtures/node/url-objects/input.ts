// What `URL` and `URLSearchParams` do with odd arguments, other objects, and each other.

class Query extends URLSearchParams {
  readonly made = 'query';
  first(): string {
    return [...this.keys()][0] ?? 'none';
  }
}

class Page extends URL {
  #visits = 0;
  visit(): string {
    this.#visits += 1;
    return `${this.pathname} ${this.#visits}`;
  }
}

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(name, code, message);
  }
}

const loose = (value: unknown): any => value;

export function main(): void {
  for (const text of ['', '?', '&', '=', '&&a&&', 'a', 'a=', '=b', 'a=b=c', '??a=1', '?a=1&a=2&', 'a+b=c+d&%26=%3D', 'é=ü&x', '%E9=%', 'a=\ud800', '\u{1f980}=1']) {
    const params = new URLSearchParams(text);
    console.log(JSON.stringify([...params]), params.size, params.toString());
  }

  const params = new URLSearchParams('a=1&b=2&a=3&c=4&a=5');
  params.set('a', 'x');
  console.log(`${params}`);
  params.append('b', '2');
  params.delete('b', '2');
  params.append(loose(7), loose(null));
  params.set(loose(undefined), loose({ toString: () => 'object' }));
  console.log(`${params}`, params.get(loose(7)), params.has(loose(7), loose(null)), params.has('7', undefined), params.has('7', 'no'), params.getAll(loose(undefined)));
  params.delete('c', undefined);
  params.append('\ud800', 'half\udc00');
  console.log([...params.values()], params.get('\ufffd'), params.has('\ud800'));

  // Iterators see what changes.
  const seen: string[] = [];
  for (const [name] of params) {
    seen.push(name);
    if (seen.length === 1) params.delete('7');
    if (seen.length === 2) params.append('late', '1');
  }
  console.log(seen);
  const iterator = params.entries();
  console.log(iterator.next(), typeof iterator[Symbol.iterator], Object.prototype.toString.call(iterator), iterator[Symbol.iterator]() === iterator);
  console.log(new URLSearchParams('b=1&é=2&a=3&\u{1f980}=4&\uffee=5&a=1&b=0').keys().toArray());
  const sorted = new URLSearchParams('b=1&é=2&a=3&\u{1f980}=4&\uffee=5&a=1&b=0');
  sorted.sort();
  console.log([...sorted].map((it) => it.join()).join(' '));

  const query = new Query('z=1&y=2');
  console.log(query.first(), query.made, query instanceof Query, query instanceof URLSearchParams, query.get('y'), new URLSearchParams(query).toString());
  const copy = new URLSearchParams(query);
  copy.append('w', '3');
  console.log(query.size, copy.size, Object.keys(URLSearchParams.prototype).join(), URLSearchParams.length, URLSearchParams.prototype.append.length);

  attempt(() => loose(params).get());
  attempt(() => loose(params).append('a'));
  attempt(() => loose(params).has());
  attempt(() => loose(params).forEach(1));
  attempt(() => URLSearchParams.prototype.get.call(loose({}), 'a'));
  attempt(() => URLSearchParams.prototype.toString.call(loose(new URL('http://a/'))));
  attempt(() => params.append(loose(Symbol('s')), 'x'));
  attempt(() => loose(URLSearchParams)('a'));

  const url = new URL('https://me:pw@example.com:8080/a/b?x=1#h');
  const own = url.searchParams;
  console.log(own === url.searchParams, own.get('x'));
  own.append('y', 'a b');
  console.log(url.href, url.search);
  url.search = '?z=9';
  console.log(own.get('z'), own.size, `${own}`);
  url.href = 'http://other/?q=1';
  console.log(own.get('q'), url.host, own === url.searchParams);
  attempt(() => (url.href = 'nonsense'));
  own.delete('q');
  console.log(url.href, own.size);
  url.port = loose(99);
  url.hash = 'top';
  url.protocol = 'https:';
  url.protocol = 'mailto:';
  console.log(url.href, url.toJSON(), url.origin);

  const page = new Page('/docs', 'http://site');
  console.log(page.visit(), page.visit(), page instanceof Page, page instanceof URL, `${page}`);
  attempt(() => Object.getOwnPropertyDescriptor(URL.prototype, 'href')!.get!.call({}));
  attempt(() => new (loose(URL))());
  attempt(() => new URL('/x'));
  console.log(Object.keys(url), JSON.stringify({ url, params }));

  // The classes themselves.
  attempt(() => loose(URL).canParse());
  attempt(() => loose(URL).parse());
  attempt(() => loose(URL)('http://a/'));
  attempt(() => new URLSearchParams(loose([['a', '1'], ['b']])));
  attempt(() => structuredClone(url));
  attempt(() => structuredClone(params));
  console.log(URL.parse('nonsense'), URL.parse('/x', 'http://a')?.href, URL.canParse('http://a'), URL.length, Object.keys(URL).join());
  console.log(Object.keys(URL.prototype).join(), Object.keys(Object.getPrototypeOf(params.keys())).join());
  console.log(new URLSearchParams(loose({ a: 1, b: null })).toString());
  console.log(url, new Page('http://site/a?b=c'), params, new URLSearchParams(), { deep: { deeper: { url, params } } });
}
