import { Buffer } from 'node:buffer';
import v8, { DefaultDeserializer, DefaultSerializer, Deserializer, Serializer, deserialize, serialize } from 'node:v8';

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    const { name, code, message } = error as Error & { code?: string };
    console.log(name, code, message);
  }
}

const hex = (text: string) => Buffer.from(text, 'hex');

class Point {
  x = 1;
  #hidden = 2;
  sum() {
    return this.x + this.#hidden;
  }
}

function errorWith(error: Error, properties: Record<string, unknown>): Error {
  error.stack = 'S';
  return Object.assign(error, properties);
}

function cyclic() {
  const object: Record<string, unknown> = {};
  object.own = object;
  return [object, object];
}

const values: [string, () => unknown][] = [
  ['small integers', () => [1, -1, 0, 63, 64, -64, -65, 2 ** 31 - 1, -(2 ** 31)]],
  ['numbers', () => ({ a: 1.5, b: -0, c: 2 ** 31, d: 2 ** 32, e: NaN, f: -Infinity })],
  ['text', () => ['a', 'é', '€', 'x€', '', '😀', 'y'.repeat(200), '€'.repeat(100)]],
  ['big integers', () => [1n, -(2n ** 70n), 0n, 2n ** 64n - 1n]],
  ['others', () => [undefined, null, true, false]],
  ['doubles', () => [1.5, 2]],
  ['holes', () => [1, , 2]],
  ['an array with a property', () => Object.assign([1], { x: 1 })],
  ['an empty array', () => []],
  ['an array of nothing', () => new Array(2)],
  ['keys', () => ({ a: 1, 2: 3, b: {} })],
  ['a date', () => new Date(0)],
  ['an expression', () => /a/dgimsuy],
  ['another expression', () => /a/v],
  ['a map', () => new Map<unknown, unknown>([[1, 2], ['a', new Map()]])],
  ['a set', () => new Set([1, 'b'])],
  ['wrapped numbers', () => [Object(1), Object(1n)]],
  ['wrapped text', () => Object('s')],
  ['wrapped booleans', () => [Object(true), Object(false)]],
  ['bytes', () => new Uint8Array([1, 2])],
  ['a part of bytes', () => new Uint16Array(new ArrayBuffer(8), 2, 2)],
  ['a buffer', () => Buffer.from('ab')],
  ['an array buffer', () => new ArrayBuffer(2)],
  ['a view', () => new DataView(new ArrayBuffer(3), 1)],
  ['a resizable buffer', () => new ArrayBuffer(1, { maxByteLength: 3 })],
  ['an instance', () => new Point()],
  ['a getter', () => ({ get x() { return 5; } })],
  ['a cycle', cyclic],
  ['an error', () => errorWith(new RangeError('m', { cause: 1 }), {})],
  ['an error of its own', () => errorWith(new Error('q'), { name: 'Foo', extra: 1 })],
  ['a symbol', () => Symbol('x')],
  ['a promise', () => Promise.resolve()],
  ['a weak map', () => new WeakMap()],
];

function formats(): void {
  for (const [name, make] of values) {
    let bytes: Buffer;
    try {
      bytes = serialize(make());
    } catch (error) {
      console.log(name, (error as Error).name, (error as Error).message);
      continue;
    }
    console.log(name, bytes.toString('hex'));
    console.log(deserialize(bytes));
  }
}

function parts(): void {
  const serializer = new Serializer();
  serializer.writeHeader();
  console.log(serializer.writeValue(new Uint8Array(new ArrayBuffer(4), 1, 2)));
  serializer.writeUint32(300);
  serializer.writeUint64(1, 2);
  serializer.writeDouble(1.5);
  serializer.writeRawBytes(Buffer.from('zz'));
  const bytes = serializer.releaseBuffer();
  console.log(bytes, serializer.releaseBuffer());
  attempt(() => serializer.writeRawBytes(1 as never));

  const deserializer = new Deserializer(bytes);
  console.log(deserializer.getWireFormatVersion(), deserializer.readHeader(), deserializer.getWireFormatVersion());
  console.log(deserializer.readValue(), deserializer.readUint32(), deserializer.readUint64());
  console.log(deserializer.readDouble(), deserializer.readRawBytes(2));
  attempt(() => deserializer.readRawBytes(5));
  attempt(() => deserializer.readUint32());
  attempt(() => deserializer.readDouble());
}

/** Writes instances of `Point` in a way of its own. */
class PointSerializer extends DefaultSerializer {
  _writeHostObject(object: object): void {
    this.writeUint32(99);
    this.writeDouble((object as Uint8Array).length);
  }
}
class PointDeserializer extends DefaultDeserializer {
  _readHostObject(): unknown {
    return { kind: this.readUint32(), length: this.readDouble() };
  }
}

function subclasses(): void {
  const serializer = new PointSerializer();
  serializer.writeHeader();
  serializer.writeValue({ bytes: new Uint8Array(7) });
  const deserializer = new PointDeserializer(serializer.releaseBuffer());
  deserializer.readHeader();
  console.log(deserializer.readValue());

  const buffer = new ArrayBuffer(4);
  const transferring = new Serializer();
  transferring.transferArrayBuffer(5, buffer);
  transferring.writeHeader();
  transferring.writeValue({ buffer });
  const receiving = new Deserializer(transferring.releaseBuffer());
  receiving.transferArrayBuffer(5, buffer);
  receiving.readHeader();
  console.log((receiving.readValue() as { buffer: ArrayBuffer }).buffer === buffer);
}

function damaged(): void {
  for (const text of ['ff10', 'ff0f', 'ff0f7a', '4901', 'ff0f5e00', '6f220161490222016249047b02', 'ff0f5302c3a9']) {
    attempt(() => deserialize(hex(text)));
  }
  attempt(() => deserialize('x' as never));
}

function memory(): void {
  const statistics = v8.getHeapStatistics();
  console.log(Object.keys(statistics));
  console.log(statistics.used_heap_size > 0, statistics.total_heap_size >= statistics.used_heap_size);
  console.log(v8.getHeapSpaceStatistics().map((space) => space.space_name));
  console.log(Object.keys(v8.getHeapCodeStatistics()));
  attempt(() => v8.setFlagsFromString(1 as never));
  attempt(() => v8.setHeapSnapshotNearHeapLimit(0));
  attempt(() => v8.startupSnapshot.addSerializeCallback(() => {}));
  console.log(Boolean(v8.startupSnapshot.isBuildingSnapshot()), typeof v8.cachedDataVersionTag());
  const isOneByte = (v8 as unknown as { isStringOneByteRepresentation(text: string): boolean }).isStringOneByteRepresentation;
  console.log(isOneByte('é'), isOneByte('€'));
  const profiler = new v8.GCProfiler();
  profiler.start();
  console.log(Object.keys(profiler.stop()).sort(), profiler.stop());
}

/** What a value is after it was written and read, and its bytes. */
function again(...given: unknown[]): void {
  attempt(() => {
    const serializer = new Serializer();
    serializer.writeHeader();
    for (const value of given) serializer.writeValue(value);
    const bytes = serializer.releaseBuffer();
    const deserializer = new Deserializer(bytes);
    deserializer.readHeader();
    return [bytes.toString('hex'), ...given.map(() => deserializer.readValue())];
  });
}

function views(): void {
  const resizable = new ArrayBuffer(4, { maxByteLength: 8 });
  again(new Uint8Array(resizable), new Uint16Array(resizable, 2, 1), new DataView(resizable));
  const bytes = new Uint8Array([1, 2]);
  const object = {};
  again(object, object, bytes, [bytes, bytes.buffer]);
  again(new SharedArrayBuffer(2));
  const detached = new ArrayBuffer(3);
  structuredClone(detached, { transfer: [detached] });
  again(detached);
}

function unusual(): void {
  again(globalThis);
  again(Object(Symbol('x')));
  again((function () { return arguments; })());
  again(Math.max);
  again(new Proxy({}, {}));
  again(new Proxy([], {}));
  again(new WeakRef({}));
  again(Math, new URL('http://a.b'), Object.create(null));
  again(Object.assign(new Array(5), { 3: 1, x: 2 }));
  again({ 4294967294: 1, 4294967295: 2, '-1': 3, 2147483648: 3 });
  again({ get a() { delete (this as { b?: number }).b; return 1; }, b: 2, c: 3 });
  const shrinking = [1, 2, 3];
  Object.defineProperty(shrinking, 0, {
    configurable: true,
    enumerable: true,
    get() { shrinking.length = 1; return 9; },
  });
  again(shrinking);
  again([1, 'a', { b: [2.5, 3] }], [new Date(5), [-0]], new Map([[0, 1]]));
  const error = new Error('c');
  error.stack = 's';
  error.cause = error;
  again(error);
  again(Object.assign(new TypeError('x'), { stack: 's', message: 5 }));

  let deep = {};
  for (let depth = 0; depth < 100_000; depth++) deep = { deep };
  attempt(() => serialize(deep));
}

function read(text: string): void {
  attempt(() => {
    const deserializer = new Deserializer(hex(text));
    deserializer.readHeader();
    return deserializer.readValue();
  });
}

/** What others may have written. */
function foreign(): void {
  for (const text of [
    'ff0f52016122', 'ff0f520161c000', 'ff0f5201618004', 'ff0f52012800', 'ff0f722e', 'ff0f72546d2201612e', 'ff0f727322017a2e',
    'ff0f55ffffffff0f', 'ff0f5a02ff00', 'ff0f4100240000', 'ff0f61052249016101', 'ff0f3f0049023f', 'ff0f420256000100',
    'ff0d42020102564200024902', 'ff0f4b', 'ff0f41ffff7f',
  ]) read(text);
}

function classes(): void {
  const { prototype } = Serializer;
  console.log(Object.keys(prototype), Object.keys(Deserializer.prototype), Object.keys(DefaultSerializer.prototype));
  console.log(Serializer.length, Deserializer.length, DefaultSerializer.name, new DefaultDeserializer(hex('6162')));
  console.log(new DefaultSerializer() instanceof Serializer, Object.keys(new Serializer()));
  attempt(() => (Serializer as unknown as () => void)());
  attempt(() => (DefaultSerializer as unknown as () => void)());
  attempt(() => prototype.writeHeader.call({} as never));
  attempt(() => new Deserializer(1 as never));

  const serializer = new Serializer() as Serializer & Record<string, unknown>;
  attempt(() => serializer.transferArrayBuffer(1, 2 as never));
  attempt(() => serializer.writeUint32('a' as never));
  attempt(() => serializer.writeDouble(Symbol('x') as never));
  serializer._getDataCloneError = function (this: unknown, ...given: unknown[]) {
    return new RangeError(`${this === serializer} ${given} ${new.target}`);
  };
  attempt(() => serializer.writeValue(Symbol('x')));
  (serializer._setTreatArrayBufferViewsAsHostObjects as (is: boolean) => void)(true);
  attempt(() => serializer.writeValue(new Uint8Array(1)));
  serializer.releaseBuffer();

  serializer._writeHostObject = () => {};
  serializer.writeHeader();
  serializer.writeValue(new Uint8Array(2));
  const deserializer = new Deserializer(serializer.releaseBuffer()) as Deserializer & Record<string, unknown>;
  deserializer.readHeader();
  deserializer._readHostObject = () => 5;
  attempt(() => deserializer.readValue());
  attempt(() => deserializer.transferArrayBuffer(1, 2 as never));
  attempt(() => new Deserializer(hex('616263')).readRawBytes(-1));
  attempt(() => new Deserializer(hex('616263')).readRawBytes('2' as never));

  // The bytes can change until they are read.
  const bytes = hex('ff0f4902');
  const changed = new Deserializer(bytes);
  changed.readHeader();
  bytes[3] = 4;
  console.log(changed.readValue());
  console.log(deserialize(serialize(Buffer.from('abcdef').subarray(1, 3))), deserialize(new Uint8Array(serialize([new Float64Array([1.5])]))));
}

export function main(): void {
  views();
  unusual();
  foreign();
  classes();
  formats();
  parts();
  subclasses();
  damaged();
  memory();
}
