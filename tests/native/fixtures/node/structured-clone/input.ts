// structuredClone, of what isn't in every program: views, transfer, errors and the web's classes.

const show = (...values: unknown[]): void => console.log(...values);

function clone(name: string, make: () => unknown, options?: () => any): void {
  try {
    show(name, structuredClone(make() as any, options?.()));
  } catch (error: any) {
    show(name, 'threw', error.name, error.code, error.message);
  }
}

function buffers(): void {
  const view = new Uint8Array([1, 2, 3, 4]).subarray(1, 3);
  const copy = structuredClone({ view, buffer: view.buffer });
  show(copy.view, copy.buffer === copy.view.buffer, copy.view.byteOffset, copy.view.buffer.byteLength);
  clone('DataView', () => new DataView(new ArrayBuffer(4), 1, 2));
  clone('Float64Array', () => new Float64Array([1.5, NaN]));
  const resizable = new ArrayBuffer(2, { maxByteLength: 8 } as any) as any;
  const tracking = structuredClone(new Uint8Array(resizable));
  (tracking.buffer as any).resize(4);
  show(tracking.length, (tracking.buffer as any).maxByteLength);

  const moved = new Uint8Array([5, 6]);
  const result = structuredClone({ moved }, { transfer: [moved.buffer] });
  show(result, moved.length, moved.buffer.byteLength);
  clone('detached', () => moved.buffer);
  clone('view of detached', () => moved);
  clone('detached again', () => 1, () => ({ transfer: [moved.buffer] }));
  const kept = new ArrayBuffer(3);
  clone('failed', () => Symbol('a'), () => ({ transfer: [kept] }));
  show(kept.byteLength);
}

function options(): void {
  const buffer = new ArrayBuffer(1);
  clone('null', () => 1, () => null);
  clone('number', () => 1, () => 5);
  clone('transfer number', () => 1, () => ({ transfer: 5 }));
  clone('transfer null', () => 1, () => ({ transfer: null }));
  clone('transfer of numbers', () => 1, () => ({ transfer: [1] }));
  clone('transfer of objects', () => 1, () => ({ transfer: [{}] }));
  clone('transfer of a view', () => 1, () => ({ transfer: [new Uint8Array(1)] }));
  clone('transfer of shared memory', () => 1, () => ({ transfer: [new SharedArrayBuffer(1)] }));
  clone('transfer twice', () => 1, () => ({ transfer: [buffer, buffer] }));
  clone('transfer set', () => 1, () => ({ transfer: new Set([buffer]) }));
  try {
    (structuredClone as any)();
  } catch (error: any) {
    show(error.name, error.code, error.message);
  }
}

function errors(): void {
  const error: any = new TypeError('wrong', { cause: { why: [1] } });
  error.stack = 'its stack';
  error.more = 1;
  const copy: any = structuredClone(error);
  show(copy instanceof TypeError, copy.stack, copy.message, copy.cause, Object.keys(copy));
  show(Object.hasOwn(structuredClone(new Error()), 'message'));
  const exception: any = structuredClone(new DOMException('stopped', 'AbortError'));
  show(exception instanceof DOMException, exception.name, exception.message, exception.code);
}

async function classes(): Promise<void> {
  const blob = structuredClone(new Blob(['text'], { type: 'text/plain' }));
  show(blob, await blob.text());
  clone('File', () => new File(['x'], 'name'));
  clone('URL', () => new URL('http://example.com'));
  clone('URLSearchParams', () => new URLSearchParams('a=1'));
  clone('Headers', () => new Headers());
  clone('Response', () => ({ in: new Response() }));
  clone('FormData', () => new FormData());
  clone('ReadableStream', () => new ReadableStream());
  clone('WritableStream', () => new WritableStream());
  clone('MessageEvent', () => new MessageEvent('message'));
  clone('Event', () => new Event('own'));
  clone('EventTarget', () => Object.assign(new EventTarget(), { a: 1 }));
  clone('AbortController', () => new AbortController());
  clone('AbortSignal', () => AbortSignal.abort());
  clone('class', () => new (class Own { #a = 1; b = 2; get c() { return this.#a; } })());
  clone('Promise', () => Promise.resolve());
  clone('WeakMap', () => new WeakMap());
  clone('Proxy', () => new Proxy({}, {}));
}

function graphs(): void {
  const cycle: any = { list: [], map: new Map(), set: new Set() };
  cycle.list.push(cycle);
  cycle.map.set(cycle, cycle.set);
  cycle.set.add(cycle.map);
  const copy = structuredClone(cycle);
  show(copy, copy.list[0] === copy, copy.map.get(copy) === copy.set, copy.set.has(copy.map));
  // A getter can make something new each time.
  const fresh = Array.from({ length: 100 }, (_, index) => ({ get value() { return { index }; } }));
  show(new Set(structuredClone(fresh).map((it) => it.value.index)).size);
}

export async function main(): Promise<void> {
  buffers();
  options();
  errors();
  await classes();
  graphs();
}
