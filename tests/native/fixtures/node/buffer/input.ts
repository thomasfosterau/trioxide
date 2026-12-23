import { Buffer as Imported, isUtf8 } from 'node:buffer';
import { StringDecoder } from 'node:string_decoder';

const attempt = (run: () => unknown) => {
  try {
    console.log(run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(name, code, message);
  }
};

function encodings(): void {
  const text = 'héllo wörld 🦀 ÿ';
  const all = ['utf8', 'hex', 'base64', 'base64url', 'latin1', 'binary', 'ascii', 'utf16le', 'ucs2'] as const;
  for (const encoding of all) {
    const buffer = Buffer.from(text, 'utf8');
    const encoded = buffer.toString(encoding);
    console.log(encoding, JSON.stringify(encoded), Buffer.from(encoded, encoding).equals(buffer));
    console.log(Buffer.byteLength(text, encoding), Buffer.isEncoding(encoding));
  }
  console.log(Buffer.from('zz11', 'hex'), Buffer.from('abc', 'hex'), Buffer.from('YW Jj\n=ZA', 'base64'));
  console.log(Buffer.from([0xff, 0x41, 0xe2, 0x82]).toString(), Buffer.from('\ud800x').toString('hex'));
  attempt(() => Buffer.from('x', 'nope' as BufferEncoding));
  attempt(() => Buffer.from(5 as never));
  attempt(() => Buffer.from(null as never));
}

function making(): void {
  console.log(Buffer.alloc(4), Buffer.alloc(5, 'ab'), Buffer.alloc(3, 7), Buffer.from([1, 256, -1, 3.7]));
  console.log(Buffer.concat([Buffer.from('ab'), Buffer.from('cd')]), Buffer.concat([Buffer.from('abcd')], 2));
  const bytes = new Uint8Array([1, 2, 3, 4]);
  const shared = Buffer.from(bytes.buffer, 1, 2);
  bytes[1] = 9;
  console.log(shared, Buffer.from(bytes), Buffer.isBuffer(shared), Buffer.isBuffer(bytes));
  console.log(shared instanceof Uint8Array, Imported === Buffer, isUtf8(Buffer.from([0xc3])));
  attempt(() => Buffer.alloc(-1));
  attempt(() => Buffer.alloc('5' as never));
}

function reading(): void {
  const buffer = Buffer.from('0102030405060708090a', 'hex');
  console.log(buffer.readUInt8(1), buffer.readUInt16BE(0), buffer.readUInt16LE(0), buffer.readInt32BE(2));
  console.log(buffer.readUIntBE(1, 3), buffer.readIntLE(0, 6), buffer.readBigUInt64BE(1), buffer.readDoubleLE(0));
  attempt(() => buffer.readUInt32LE(8));
  attempt(() => buffer.readUInt8(1.5));
  const out = Buffer.alloc(16);
  console.log(out.writeUInt16BE(0x1234), out.writeInt32LE(-2, 2), out.writeFloatBE(1.5, 6), out.write('hey', 11));
  console.log(out);
  attempt(() => out.writeUInt8(256));
  attempt(() => out.writeInt16BE(40000, 0));
}

function comparing(): void {
  const buffer = Buffer.from('this is a buffer');
  console.log(buffer.indexOf('is'), buffer.indexOf('is', 3), buffer.lastIndexOf('is'), buffer.indexOf('zz'));
  console.log(buffer.indexOf(Buffer.from('buf')), buffer.includes(98), buffer.includes('é'));
  console.log(Buffer.compare(Buffer.from('a'), Buffer.from('b')), Buffer.from('b').compare(Buffer.from('a')));
  const part = buffer.subarray(5, 7);
  part[0] = 65;
  console.log(buffer.toString(), part.toString(), buffer.slice(-6).toString(), buffer.toString('utf8', 2, 6));
  console.log(buffer.copy(buffer, 0, 10), buffer.toString(), buffer.fill('xy', 2, 7).toString());
  console.log(JSON.stringify(Buffer.from('hi')), Buffer.from(JSON.parse(JSON.stringify(Buffer.from('hi')))));
  console.log(Buffer.from([1, 2, 3, 4]).swap16(), Buffer.from('abc').reverse().toString());
  console.log(Buffer.from('ab').map((it) => it + 1), [...Buffer.from('ab').entries()]);
}

function decoding(): void {
  const decoder = new StringDecoder('utf8');
  const bytes = Buffer.from('a€🦀');
  const parts = [...bytes].map((byte) => decoder.write(Buffer.from([byte])));
  console.log(parts, JSON.stringify(decoder.end(Buffer.from([0xe2]))));
  const base64 = new StringDecoder('base64');
  console.log(base64.write(Buffer.from('ab')), base64.write(Buffer.from('cd')), base64.end());
}

export function main(): void {
  encodings();
  making();
  reading();
  comparing();
  decoding();
}
