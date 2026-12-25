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

export function main(): void {
  formats();
  parts();
  subclasses();
  damaged();
  memory();
}
