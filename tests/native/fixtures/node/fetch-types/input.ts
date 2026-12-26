import { Blob as BufferBlob, Buffer } from 'node:buffer';

type Failure = NodeJS.ErrnoException;

function describe(error: unknown): string {
  if (!(error instanceof Error)) return `value ${String(error)}`;
  const { name, code, message } = error as Failure;
  return `${name} ${code} ${message}`;
}

/** Shows what a promise or a call gives. */
async function attempt(label: string, action: () => unknown): Promise<void> {
  try {
    console.log(label, await action());
  } catch (error) {
    console.log(label, 'failed:', describe(error));
  }
}

async function chunks(stream: ReadableStream): Promise<unknown[]> {
  const all: unknown[] = [];
  for await (const chunk of stream) all.push(chunk);
  return all;
}

async function blobs(): Promise<void> {
  const blob = new Blob(['ab', new Uint8Array([99, 100]), new Uint16Array([101]).buffer, new Blob(['é'])], { type: 'Text/Plain' });
  console.log(blob, blob.size, blob.type, await blob.text(), await blob.bytes());
  console.log(await chunks(blob.stream()), await blob.arrayBuffer());
  const part = blob.slice(1, -3, 'x/y');
  console.log(part, await part.text(), await blob.slice(-2).text(), await blob.slice(5, 2).text(), await blob.slice(1).slice(1, 3).text());
  console.log(new Blob(['a\r\nb\nc'], { endings: 'native' }).size, new Blob(['a'], { type: 'é' }).type, new Blob([1, {}, null] as unknown as string[]).size);
  const file = new File(['hello'], 'a.txt', { type: 'text/plain', lastModified: 5 });
  console.log(file, file instanceof Blob, await file.text(), file.slice(0, 2) instanceof File, String(file));
  console.log({ a: { b: { c: file } } }, Object.keys(Blob.prototype), Object.keys(File.prototype));
  await attempt('sources', () => new Blob('a' as unknown as string[]));
  await attempt('options', () => new Blob([], 1 as object));
  await attempt('endings', () => new Blob([], { endings: 'x' as 'native' }));
  await attempt('name', () => new (File as unknown as new (bits: string[]) => File)([]));
  await attempt('this', () => Object.getOwnPropertyDescriptor(Blob.prototype, 'size')!.get!.call({}));
  const reader = blob.stream().getReader({ mode: 'byob' });
  console.log(await reader.read(new Uint8Array(3)), await reader.read(new Uint8Array(3)));
}

async function headers(): Promise<void> {
  const own = new Headers({ 'Content-Type': 'text/html', b: ' 2 ', A: '1' });
  own.append('a', '3');
  own.append('Set-Cookie', 'x=1');
  own.append('set-cookie', 'y=2');
  own.append('Cookie', 'p');
  own.append('Cookie', 'q');
  console.log(own, [...own], own.get('A'), own.get('none'), own.has('B'), own.getSetCookie(), own.get('set-cookie'));
  own.set('b', 'new');
  own.set('c', ' \t spaced\r\n');
  own.set('d', 'caf\xe9');
  own.set('E', 5 as unknown as string);
  own.append('e', null as unknown as string);
  console.log([...own], own.get('b'), own.has('E'));
  own.delete('SET-cookie');
  console.log([...own.keys()].join(), [...own.values()].join(), own.getSetCookie());
  own.forEach((value, key, all) => console.log(key, value, all === own));
  console.log(new Headers([['a', '1'], ['a', '2']]), new Headers(own), new Headers(new Map([['m', '1']])), new Headers());
  console.log(own.entries(), Object.prototype.toString.call(own.keys()), Object.keys(Headers.prototype).join());
  // What headers are made from can run code, and need not be made of strings.
  const reads: string[] = [];
  const getters = {
    get late() {
      reads.push('late');
      return '1';
    },
    early: 2,
  };
  console.log(new Headers(getters as unknown as Record<string, string>), reads);
  const odd = [['x', 1], new Set(['y', 'z'])] as unknown as [string, string][];
  console.log(new Headers(odd), new Headers({ 7: 'seven', e: 'é' } as Record<string, string>).get('7'));
  class Pairs extends Array<[string, string]> {
    override *[Symbol.iterator](): ArrayIterator<[string, string]> {
      yield ['own', 'iterator'];
    }
  }
  console.log(new Headers(new Pairs(['a', '1'], ['b', '2'])));
  const cookies = new Headers([['Set-Cookie', 'a=1'], ['set-cookie', 'b=2'], ['Cookie', 'c'], ['cookie', 'd']]);
  console.log([...cookies], cookies.get('SET-COOKIE'), cookies.getSetCookie());
  cookies.set('Set-Cookie', 'c=3');
  console.log([...new Headers(cookies)], cookies.has('sEt-cOoKiE'));
  await attempt('partly', () => new Headers([['fine', '1'], ['line', 'a\nb']]));
  await attempt('wide', () => new Headers([['fine', '\u0100']]));
  await attempt('name', () => new Headers({ 'a b': '1' }));
  await attempt('value', () => own.set('a', 'x\ny'));
  await attempt('wide', () => own.set('a', 'ő'));
  await attempt('pair', () => new Headers([['a']] as unknown as [string, string][]));
  await attempt('init', () => new Headers('a' as unknown as HeadersInit));
  await attempt('null', () => new Headers(null as unknown as HeadersInit));
  await attempt('numbers', () => new Headers([1] as unknown as HeadersInit));
  await attempt('no value', () => (own.append as (name: string) => void)('a'));
  await attempt('bad name', () => own.get('a b'));
  await attempt('has bad name', () => own.has(''));
  await attempt('immutable', () => Response.error().headers.set('a', 'b'));
  await attempt('no name', () => (own.get as () => string)());
  await attempt('symbol', () => own.get(Symbol('s') as unknown as string));
  await attempt('this', () => Headers.prototype.get.call({} as Headers, 'a'));
  await attempt('callback', () => own.forEach(1 as unknown as () => void));
}

async function forms(): Promise<void> {
  const form = new FormData();
  form.append('a', '1');
  form.append('b', 'x\ny');
  form.append('a', 2 as unknown as string);
  form.append('file', new File(['hi'], 'h.txt', { type: 'text/plain', lastModified: 1 }));
  console.log(form.get('a'), form.getAll('a'), form.has('b'), form.get('none'), [...form.keys()].join());
  form.set('a', 'only');
  console.log(form, [...form].length, Object.keys(FormData.prototype).join());
  form.append('blob', new Blob(['zz'], { type: 'x/y' }), 'name "q".bin');
  const { name, size, type } = form.get('blob') as File;
  console.log(name, size, type);
  const response = new Response(form);
  console.log(response.headers.get('content-type')!.replace(/\d{11}$/, 'N'));
  const text = await response.clone().text();
  console.log(text.replace(/undici-\d{12}/g, 'undici-N'));
  const back = await response.formData();
  back.delete('b');
  for (const [key, value] of back) console.log(key, typeof value === 'string' ? value : [value.name, value.type, await value.text()]);
  const encoded = await new Response(new URLSearchParams({ a: '1 2', b: 'é' })).formData();
  console.log(encoded);
  const manual = ['--x', 'Content-Disposition: form-data; name="a%22"', 'Content-Transfer-Encoding: base64', '', 'aGk=', '--x', 'content-type: a/b', 'content-disposition: form-data; name="f"; filename="é"', '', '1', '2', '--x--', ''].join('\r\n');
  const parsed = await new Response(manual, { headers: { 'content-type': 'multipart/form-data; boundary="x"' } }).formData();
  console.log([...parsed.keys()], parsed.get('a"'), (parsed.get('f') as File).name, (parsed.get('f') as File).type, await (parsed.get('f') as File).text());
  await attempt('malformed', () => new Response('--y', { headers: { 'content-type': 'multipart/form-data; boundary=x' } }).formData());
  await attempt('no boundary', () => new Response('--y', { headers: { 'content-type': 'multipart/form-data' } }).formData());
  await attempt('no form', () => new Response('a').formData());
  await attempt('text with a name', () => form.append('a', 'b' as unknown as Blob, 'c'));
  await attempt('missing', () => (form.append as (name: string) => void)('a'));
  await attempt('argument', () => new FormData({} as unknown as undefined));
}

async function responses(): Promise<void> {
  const text = new Response('héllo', { status: 201, statusText: 'Made', headers: { 'X-A': '1' } });
  console.log(text, text.ok, text.body!.constructor.name);
  console.log(await text.text(), text.bodyUsed);
  await attempt('again', () => text.text());
  await attempt('clone used', () => text.clone());
  const json = Response.json({ a: [1, 2] }, { status: 400 });
  console.log(json.headers.get('content-type'), json.ok, await json.json());
  const redirect = Response.redirect('http://example.com/é#x', 301);
  console.log(redirect.status, redirect.headers.get('location'), redirect.redirected, redirect.url === '');
  await attempt('immutable', () => redirect.headers.set('a', 'b'));
  console.log(Response.error(), await new Response().text(), new Response(null).body);
  console.log(await new Response(new Uint8Array([1, 2, 3]).subarray(1)).bytes(), await new Response(new Uint8Array([4]).buffer).arrayBuffer());
  const blob = await new Response('x', { headers: { 'content-type': 'Text/HTML; Charset="utf-8"; a="b c"' } }).blob();
  console.log(blob, await blob.text());
  const typed = new Response(new Blob(['b'], { type: 'q/r' }));
  console.log(typed.headers.get('content-type'), (await typed.blob()).type);
  const first = new Response('shared');
  const second = first.clone();
  console.log(await first.text(), await second.text());
  const stream = new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(new TextEncoder().encode('from '));
      controller.enqueue(new TextEncoder().encode('a stream'));
      controller.close();
    },
  }));
  console.log(stream.headers.get('content-type'), await stream.text());
  async function* generate(): AsyncGenerator<Uint8Array> {
    yield new Uint8Array([65]);
    yield new Uint8Array([66, 67]);
  }
  console.log(await new Response(generate() as unknown as BodyInit).text());
  await attempt('not bytes', () => new Response(new ReadableStream({ start: (own) => (own.enqueue('x'), own.close()) })).text());
  await attempt('bad json', () => new Response('{').json());
  await attempt('no json', () => Response.json(undefined));
  await attempt('status', () => new Response('', { status: 99 }));
  await attempt('no body', () => new Response('x', { status: 204 }));
  await attempt('status text', () => new Response('', { statusText: 'a\nb' }));
  await attempt('redirect status', () => Response.redirect('http://a', 200));
  await attempt('redirect url', () => Response.redirect('nowhere'));
  await attempt('init', () => new Response('', 1 as unknown as ResponseInit));
  await attempt('this', () => Response.prototype.text.call({} as Response));
  console.log(await new Response('\ufeffbom').text(), await new Response(5 as unknown as string).text());
  console.log(Object.keys(Response.prototype).join(), Object.keys(Response).join());
}

async function requests(): Promise<void> {
  const get = new Request('http://example.com/a?b#c');
  console.log(get, get.duplex, get.body, get.bodyUsed);
  const post = new Request(get, { method: 'post', body: '{"a":1}', headers: { 'Content-Type': 'application/json' }, cache: 'no-store' });
  console.log(post.method, post.url, post.cache, post.headers, await post.clone().json(), post.bodyUsed, post.mode);
  const copy = new Request(post);
  console.log(post.bodyUsed, await copy.text(), copy.headers.get('content-type'));
  await attempt('used', () => new Request(post));
  await attempt('clone used', () => post.clone());
  console.log(new Request('http://a', { method: 'PATCH' }).method, new Request('http://a', { method: 'custom' }).method, new Request(new URL('http://a/b')).url);
  const controller = new AbortController();
  const cancellable = new Request('http://a', { signal: controller.signal, headers: [['x', 'y']] });
  const cloned = cancellable.clone();
  console.log(cancellable.signal === controller.signal, cancellable.signal.aborted);
  controller.abort('why');
  console.log(cancellable.signal.reason, cloned.signal.aborted, new Request(cancellable).signal.aborted, [...cloned.headers]);
  await attempt('url', () => new Request('/a'));
  await attempt('credentials', () => new Request('http://a:b@c'));
  await attempt('get body', () => new Request('http://a', { body: 'x' }));
  await attempt('method', () => new Request('http://a', { method: 'a b' }));
  await attempt('trace', () => new Request('http://a', { method: 'trace' }));
  await attempt('mode', () => new Request('http://a', { mode: 'x' as RequestMode }));
  await attempt('navigate', () => new Request('http://a', { mode: 'navigate' }));
  await attempt('no-cors', () => new Request('http://a', { mode: 'no-cors', method: 'PUT' }));
  await attempt('only-if-cached', () => new Request('http://a', { cache: 'only-if-cached' }));
  await attempt('signal', () => new Request('http://a', { signal: {} as AbortSignal }));
  await attempt('duplex', () => new Request('http://a', { method: 'POST', body: new ReadableStream() }));
  await attempt('referrer', () => new Request('http://a', { referrer: 'x' }));
  await attempt('none', () => new (Request as unknown as new () => Request)());
  await attempt('window', () => new Request('http://a', { window: 1 as unknown as null }));
  const streamed = new Request('http://a', { method: 'POST', body: new Blob(['s']).stream(), duplex: 'half' } as RequestInit);
  console.log(await streamed.text(), new Request('http://a', { referrer: 'http://b/c', keepalive: true, integrity: 'i', redirect: 'manual' }));
  console.log(Object.keys(Request.prototype).filter((name) => name !== 'attribute').sort().join());
}

/** The number of promise jobs that reading takes. */
async function jobs(label: string, read: () => Promise<unknown>): Promise<void> {
  let isDone = false;
  let count = 0;
  const counting = (async () => {
    while (!isDone) {
      count++;
      await undefined;
    }
  })();
  await read();
  isDone = true;
  await counting;
  console.log(label, count);
}

async function order(): Promise<void> {
  console.log(BufferBlob === Blob, await new Blob([Buffer.from('xy')]).text());
  for (const parts of [[], ['a'], ['a', 'b', 'c']]) {
    await jobs('bytes', () => new Blob(parts).arrayBuffer());
    await jobs('stream', () => chunks(new Blob(parts).stream()));
    await jobs('response', () => new Response(new Blob(parts)).text());
  }
  await jobs('text', () => new Response('x').text());
  await jobs('clone', () => new Response('x').clone().text());
  await jobs('no body', () => new Response().text());
  await jobs('request', () => new Request(new Request('http://a', { method: 'POST', body: 'x' })).text());
}

/** Bodies are copies of the bytes that they are made of. */
async function copies(): Promise<void> {
  const make = [
    (bytes: Uint8Array) => new Response(bytes),
    (bytes: Uint8Array) => new Response(bytes.buffer),
    (bytes: Uint8Array) => new Request('http://a', { method: 'POST', body: bytes }),
  ];
  for (const create of make) {
    const bytes = new Uint8Array([65, 66, 67]);
    const [first, second] = [create(bytes), create(bytes)];
    bytes.fill(90);
    const clone = first.clone();
    const [text, buffer] = [await first.text(), new Uint8Array(await clone.arrayBuffer())];
    buffer[0] = 97;
    console.log(text, buffer.join(), await second.text(), bytes.join(), bytes.length);
  }
  const chunks = [];
  for await (const chunk of new Response(new Uint8Array([1, 2])).body!) chunks.push(chunk);
  console.log(chunks);
  console.log(await Response.json({ text: 'é\ud800' }).text());
}

export async function main(): Promise<void> {
  await copies();
  await blobs();
  await headers();
  await forms();
  await responses();
  await requests();
  await order();
}
