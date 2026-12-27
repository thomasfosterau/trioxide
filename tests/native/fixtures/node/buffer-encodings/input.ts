import { StringDecoder } from 'node:string_decoder';

type Slice = (start?: number, end?: number) => string;
type Write = (text: unknown, offset?: number, length?: number) => number;
const ENCODINGS = ['ascii', 'latin1', 'utf8', 'ucs2', 'hex', 'base64', 'base64url'] as const;

function tryIt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

function decode(name: BufferEncoding, chunks: Uint8Array[]): void {
  const decoder = new StringDecoder(name) as StringDecoder & Record<string, unknown>;
  for (const chunk of chunks) {
    const text = decoder.write(chunk as Buffer);
    console.log(name, JSON.stringify(text), decoder.lastNeed, decoder.lastTotal, decoder.lastChar);
  }
  console.log(name, 'end', JSON.stringify(decoder.end()), decoder.lastNeed);
}

export function main(): void {
  const bytes = Buffer.from('héllo wörld');
  for (const encoding of ENCODINGS) {
    const slice = (bytes as unknown as Record<string, Slice>)[`${encoding}Slice`]!;
    for (const range of [[], [1], [1, 4], [3, 2], [0, 100], [-1], [100], [undefined, 3], [1.7, 3.2]] as number[][]) {
      tryIt(`${encoding}Slice ${range.join()}`, () => JSON.stringify(slice.call(bytes, ...range)));
    }
    for (const args of [['6162'], ['6162', 2], ['6162', 1, 2], ['6162', 20], ['6162', 9, 9], [5], ['']]) {
      const into = Buffer.alloc(10);
      const write = (into as unknown as Record<string, Write>)[`${encoding}Write`]!;
      const own = args as [unknown, number?, number?];
      tryIt(`${encoding}Write ${args.join()}`, () => `${write.call(into, ...own)} ${into.toString('hex')}`);
    }
  }
  console.log(bytes.toLocaleString('hex', 0, 2), (bytes as unknown as { inspect(): string }).inspect());

  const euro = Buffer.from('a€b𝒳c');
  decode('utf8', [...euro].map((byte) => Uint8Array.of(byte)));
  decode('utf8', [euro.subarray(0, 2), euro.subarray(2, 7), Uint8Array.of(0xff, 0xe2)]);
  const wide = Buffer.from('a𝒳b', 'utf16le');
  decode('utf16le', [wide.subarray(0, 3), wide.subarray(3, 4), wide.subarray(4, 5), wide.subarray(5)]);
  decode('base64', [euro.subarray(0, 4), euro.subarray(4, 6)]);
  decode('hex', [euro.subarray(0, 2)]);
  const decoder = new StringDecoder('utf8');
  const views = new Uint16Array([0x6261, 0xace2]);
  console.log(JSON.stringify(decoder.write(views as unknown as Buffer)));
  console.log(JSON.stringify(decoder.write(new DataView(Uint8Array.of(0x82).buffer) as unknown as Buffer)));
  console.log(decoder.write('text' as unknown as Buffer));
  tryIt('write 5', () => decoder.write(5 as unknown as Buffer));
  tryIt('encoding', () => new StringDecoder('utf-7' as BufferEncoding));

  // Text and broken text, cut everywhere.
  const all = Buffer.from('61e282ac62f0909480c3f09dc328e282f09d9240edb080ff7a80', 'hex');
  const seen: Record<string, string[]> = {};
  for (const encoding of ['utf8', 'utf16le', 'base64', 'base64url', 'latin1', 'ascii', 'hex'] as const) {
    for (const size of [1, 2, 3, 4, 5, 7]) {
      const parts = new StringDecoder(encoding);
      let text = '';
      for (let at = 0; at < all.length; at += size) {
        text += `${parts.write(all.subarray(at, at + size))}|`;
      }
      (seen[encoding] ??= []).push(`${text}${parts.end()}`);
    }
  }
  console.log(JSON.stringify(seen));
}
