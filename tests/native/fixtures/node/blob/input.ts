// The edges of `Blob` and `File`: conversions, slices, classes that extend them, and streams.

async function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, await action());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

class Named extends Blob {
  label = 'own';
  #hidden = 1;
  get shown() {
    return `${this.label} ${this.size} ${this.#hidden}`;
  }
}

class Picture extends File {
  constructor() {
    super(['pixels'], 'a.png', { type: 'IMAGE/PNG', lastModified: 5 });
  }
}

async function slices() {
  const blob = new Blob(['abc', 'def', 'ghi'], { type: 'a/b' });
  const places: unknown[][] = [
    [], [2], [2, 5], [-4], [-4, -2], [5, 2], [100], [NaN, 4], [Infinity], ['2', '7'], [1.9, 4.9], [undefined, 4],
    [-100, 100], [null, 4], [0, 3, 'X/Y'], [0, 3, 'é'], [3, 6, null],
  ];
  for (const place of places) {
    const part = (blob.slice as any)(...place);
    console.log(place, part.size, JSON.stringify(part.type), await part.text());
  }
  await attempt('a bigint', () => blob.slice(2n as any));
  console.log(await blob.slice(1, 8).slice(1, 6).slice(-3).text());
}

async function parts() {
  function* sources() {
    yield 'one';
    yield new Uint8Array([33, 34, 35, 36]).subarray(1, 3);
    yield new DataView(new Uint8Array([65, 66, 67]).buffer, 1);
  }
  console.log(await new Blob(sources() as any).text());
  console.log(await new Blob(new Set([1, true, undefined, { toString: () => 'shown' }]) as any).text());
  console.log(await new Blob(['\ud800', '\ufeffx']).bytes(), await new Blob(['\ufeffx']).text());
  console.log(await new Blob([new Uint8Array([0xff, 0xe2, 0x82, 0x41])]).text(), new Blob(['', new Blob([])]).size);
  const bytes = new Uint8Array([1, 2]);
  const blob = new Blob([bytes]);
  bytes[0] = 9;
  const [first, second] = [await blob.bytes(), await blob.bytes()];
  first[1] = 7;
  console.log(first, second);
  const closed: string[] = [];
  const failing = {
    [Symbol.iterator]: () => ({
      next: () => ({ value: Symbol('no'), done: false }),
      return: () => (closed.push('closed'), {}),
    }),
  };
  await attempt('a symbol', () => new Blob(failing as any));
  console.log(closed);
  const detached = new ArrayBuffer(4);
  structuredClone(detached, { transfer: [detached] });
  await attempt('detached', () => new Blob([detached]).size);
  await attempt('null', () => new Blob(null as any));
  await attempt('a number', () => new Blob(5 as any));
  await attempt('no function', () => new Blob({ [Symbol.iterator]: 5 } as any));
  await attempt('no options', () => new Blob([], null as any).type === '');
  await attempt('without new', () => (Blob as any)([]));
}

async function classes() {
  const named = new Named(['four']);
  console.log(named.shown, named instanceof Blob, Object.keys(named), Object.getPrototypeOf(named) === Named.prototype);
  console.log(Named.name, Object.prototype.toString.call(named), await named.slice(1).text(), named.slice(0) instanceof Named);
  const picture = new Picture();
  console.log(picture, picture.name, picture.type, picture.lastModified, picture instanceof File);
  console.log(new File([], 'é\ud800', { lastModified: 1.5 }), new File([], 5 as any, { lastModified: 'x' as any }).lastModified);
  console.log(Blob.length, File.length, Object.getPrototypeOf(File) === Blob, `${new Blob([])}`, [[[[new Blob([])]]]]);
  await attempt('no name', () => new (File as any)([]));
  await attempt('name of a blob', () => Object.getOwnPropertyDescriptor(File.prototype, 'name')!.get!.call(new Blob([])));
  await attempt('text of nothing', () => Blob.prototype.text.call({} as any));
  await attempt('slice of nothing', () => Blob.prototype.slice.call({} as any));
  const copy = structuredClone(picture) as Blob;
  console.log(copy, await copy.text(), copy instanceof File);
}

async function streams() {
  const blob = new Blob(['ab', 'cde', 'f']);
  const chunks: unknown[] = [];
  for await (const chunk of blob.stream() as any) chunks.push(chunk);
  console.log(chunks, blob.stream());

  const reader = blob.stream().getReader({ mode: 'byob' });
  for (;;) {
    const { done, value } = await reader.read(new Uint8Array(4));
    console.log(done, value);
    if (done) break;
  }
  await reader.closed;

  const other = blob.stream();
  const own = other.getReader();
  console.log(await own.read(), await own.cancel('enough'), await own.read());
  const early = blob.stream().getReader();
  const waiting = early.read();
  await early.cancel(new Error('early'));
  console.log(await waiting);
  const [one, two] = blob.stream().tee();
  console.log(await new Response(one).text(), await new Response(two).text());
  console.log(await new Response(new Blob([]).stream()).text() === '');
}

export async function main() {
  await slices();
  await parts();
  await classes();
  await streams();
}
