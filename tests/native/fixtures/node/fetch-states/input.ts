// What is only made once a program asks for it: the promise of a reader and the signal of a request.
import { getEventListeners } from 'node:events';

const settled = (promise: Promise<unknown>) => promise.then((value) => `fulfilled ${value}`, (error) => `rejected ${error}`);

async function closing(): Promise<void> {
  let source!: ReadableStreamDefaultController<string>;
  const make = () => new ReadableStream<string>({ start: (controller) => void (source = controller) });

  const early = make().getReader();
  const before = early.closed;
  source.close();
  console.log(early.closed === before, await settled(before));

  const late = make().getReader();
  source.close();
  console.log(late.closed === late.closed, await settled(late.closed));
  late.releaseLock();
  console.log(await settled(late.closed));

  const failed = make().getReader();
  source.error(new Error('no'));
  console.log(await settled(failed.closed), await settled(failed.read()));

  const stream = make();
  const released = stream.getReader();
  const pending = released.closed;
  released.releaseLock();
  console.log(released.closed === pending, await settled(pending));

  const closed = make();
  source.close();
  console.log(await settled(closed.getReader().closed));
  const errored = make();
  source.error('why');
  const reader = errored.getReader();
  console.log(await settled(reader.closed));
  const old = reader.closed;
  reader.releaseLock();
  console.log(reader.closed === old, await settled(reader.closed));
}

/** Bodies whose bytes are known, next to other promise jobs. */
async function bodies(): Promise<void> {
  const log: string[] = [];
  let isDone = false;
  const ticks = (async () => {
    for (let tick = 0; !isDone && tick < 200; tick++) {
      log.push(`${tick}`);
      await undefined;
    }
  })();
  const reader = new Response('text').body!.getReader();
  void reader.closed.then(() => log.push('closed'));
  log.push(`${(await reader.read()).value?.length}`);
  log.push(`${(await reader.read()).done}`);
  const empty = new Response('').body!.getReader();
  log.push(`${(await empty.read()).done}`);
  const [one, other] = new Response(new Uint8Array(3)).body!.tee();
  log.push(await new Response(one).text(), await new Response(other).text());
  isDone = true;
  await ticks;
  console.log(JSON.stringify(log.join(' ')));

  const byob = new Response('12345').body!.getReader({ mode: 'byob' });
  console.log((await byob.read(new Uint8Array(3))).value, (await byob.read(new Uint8Array(3))).value);
  console.log(await byob.read(new Uint8Array(3)));

  const canceled = new Response('text').body!;
  await canceled.cancel();
  console.log(await settled(canceled.getReader().closed));
  const response = new Response('twice');
  await response.text();
  console.log(response.bodyUsed, await settled(response.text()));
}

/** The signal of a request follows the one it was made with by a listener. */
function followers(): void {
  const log = (name: string) => () => console.log(name);
  const controller = new AbortController();
  const { signal } = controller;
  signal.addEventListener('abort', log('before'));
  const request = new Request('http://localhost/', { signal });
  const second = new Request(request);
  signal.addEventListener('abort', log('after'));
  console.log(getEventListeners(signal, 'abort').length, getEventListeners(request.signal, 'abort').length);
  const either = AbortSignal.any([request.signal, new AbortController().signal]);
  either.addEventListener('abort', log('either'));
  request.signal.addEventListener('abort', log('request'));
  second.signal.addEventListener('abort', (event) => console.log('second', event.type, event.target === second.signal));
  controller.abort('why');
  console.log(request.signal.reason, second.signal.reason, either.reason, second.clone().signal.reason);
  console.log(new Request('http://localhost/', { signal }).signal.reason, getEventListeners(signal, 'abort').length);

  const patched = new AbortController();
  const add = patched.signal.addEventListener;
  patched.signal.addEventListener = function (this: AbortSignal, ...args: unknown[]) {
    console.log('adds', args[0]);
    return Reflect.apply(add, this, args);
  };
  const follower = new Request('http://localhost/', { signal: patched.signal });
  follower.signal.addEventListener('abort', log('patched'));
  patched.abort();
  console.log((follower.signal.reason as Error).name, follower.signal.reason === patched.signal.reason);
}

async function signals(): Promise<void> {
  const request = new Request('http://localhost/', { method: 'POST', body: 'b', headers: { a: '1' } });
  const { signal } = request;
  console.log(signal === request.signal, signal.aborted, signal instanceof AbortSignal);

  const controller = new AbortController();
  const follower = new Request('http://localhost/', { signal: controller.signal });
  const copy = follower.clone();
  const next = new Request(follower);
  const apart = new Request(follower, { signal: null });
  console.log(copy.signal === follower.signal, next.signal === follower.signal);
  next.signal.addEventListener('abort', () => console.log('aborted'));
  controller.abort('reason');
  console.log(follower.signal.reason, copy.signal.reason, next.signal.reason, apart.signal.aborted);
}

/** Copies have all that the original has, and change on their own. */
async function copies(): Promise<void> {
  const request = new Request('http://localhost/a?b#c', {
    method: 'put', body: 'body', headers: { a: '1' }, mode: 'same-origin', credentials: 'omit', cache: 'no-store',
    redirect: 'manual', referrerPolicy: 'origin', keepalive: false,
  });
  const copy = request.clone();
  copy.headers.set('a', '2');
  for (const own of [request, copy]) {
    console.log(own.method, own.url, own.headers.get('a'), own.mode, own.credentials, own.cache, own.redirect);
    console.log(own.referrer, own.referrerPolicy, own.integrity, own.keepalive, await own.text());
  }

  const response = new Response('body', { status: 201, statusText: 'Made', headers: { a: '1' } });
  const other = response.clone();
  other.headers.append('a', '2');
  for (const own of [response, other]) {
    console.log(own.type, own.url, own.redirected, own.status, own.ok, own.statusText, own.headers.get('a'), await own.text());
  }
  const failed = Response.error();
  console.log(failed.type, failed.status, failed.clone().type);
  const moved = Response.redirect('http://localhost/there', 307);
  console.log(moved.type, moved.status, moved.headers.get('location'));
}

/** Iterators see what changes meanwhile, and copies have each cookie on its own. */
function headers(): void {
  const own = new Headers({ b: '2', 'Set-Cookie': 'x=1' });
  own.append('set-cookie', 'y=2');
  own.append('B', '3');
  const iterator = own.entries();
  console.log(iterator.next(), own.keys().next(), own.values().next());
  own.set('a', '1');
  own.append('c', '4');
  console.log(iterator.next(), iterator.next(), iterator.next(), iterator.next(), iterator.next());
  own.append('d', '5');
  own.append('e', '6');
  console.log(iterator.next(), iterator.next(), iterator.next());
  own.delete('set-cookie');
  console.log([...own], iterator.next());
  own.forEach((value, name, of) => console.log(name, value, of === own));

  const cookies = new Headers([['Set-Cookie', 'x=1'], ['set-cookie', 'y=2'], ['z', 'w']]);
  for (const copy of [new Headers(cookies), new Response(null, { headers: cookies }).headers]) {
    copy.append('z', 'v');
    console.log(copy.getSetCookie(), [...copy.values()]);
  }
  console.log([...cookies.keys()], [...new Headers(new Headers())]);
  const next = Object.getPrototypeOf(own.keys()).next as () => unknown;
  try {
    next.call({});
  } catch (error) {
    console.log((error as Error).name);
  }
}

export async function main(): Promise<void> {
  headers();
  await closing();
  await bodies();
  followers();
  await signals();
  await copies();
}
