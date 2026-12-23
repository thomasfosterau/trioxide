// CompressionStream and DecompressionStream. How well something is compressed isn't compared:
// that depends on the version of zlib.
import { Buffer } from "node:buffer";
import * as web from "node:stream/web";

type Coded = Error & { code?: string; errno?: number };

const formats = ["gzip", "deflate", "deflate-raw"] as const;

// "hello world", as Node's zlib writes it.
const hello = {
  gzip: "H4sIAAAAAAAAA8tIzcnJVyjPL8pJAQCFEUoNCwAAAA==",
  deflate: "eJzLSM3JyVcozy/KSQEAGgsEXQ==",
  "deflate-raw": "y0jNyclXKM8vykkBAA==",
};

function said(error: unknown): string {
  const { constructor, code, message, cause } = error as Coded;
  const reason = cause as Coded | undefined;
  return [constructor.name, code, message, reason?.message, reason?.code, reason?.errno].join("|");
}

async function run(
  stream: CompressionStream | DecompressionStream,
  chunks: Uint8Array[],
): Promise<Uint8Array> {
  const writer = stream.writable.getWriter();
  // Node fails the write after the wrong one, or closing. The standard fails the wrong one.
  const written = Promise.allSettled([...chunks.map((chunk) => writer.write(chunk as never)), writer.close()]);
  const output: Uint8Array[] = [];
  try {
    for await (const chunk of stream.readable) output.push(chunk);
  } catch (error) {
    console.log("  read:", said(error));
  }
  const last = (await written).at(-1)!;
  if (last.status === "rejected") console.log("  close:", said(last.reason));
  return Buffer.concat(output);
}

async function roundTrips(): Promise<void> {
  let seed = 1;
  const noise = Uint8Array.from({ length: 200_000 }, () => (seed = (seed * 48271) % 2147483647) & 255);
  const text = new TextEncoder().encode("the quick brown fox ".repeat(20_000));
  for (const format of formats) {
    for (const chunks of [[text], [noise], [], [new Uint8Array(0)], [text, noise, text.subarray(7, 99)]]) {
      const packed = await run(new CompressionStream(format), chunks);
      const unpacked = await run(new DecompressionStream(format), [packed]);
      const whole = Buffer.concat(chunks);
      console.log(format, whole.length, packed.length < 0.6 * whole.length, whole.equals(unpacked));
    }
  }
}

async function broken(): Promise<void> {
  const cat = (...parts: (Uint8Array | number[])[]) => Buffer.concat(parts.map((part) => Buffer.from(part)));
  for (const format of formats) {
    const data = Buffer.from(hello[format], "base64");
    const cases: Record<string, Uint8Array[]> = {
      whole: [data],
      bytes: [...data].map((byte) => Buffer.from([byte])),
      "cut off": [data.subarray(0, -2)],
      "with nothing": [],
      twice: [data, data],
      "with zeros after it": [cat(data, [0, 0])],
      "with a zero after it": [data, Buffer.from([0])],
    };
    if (format !== "deflate-raw") {
      cases["with a wrong header"] = [Buffer.from("garbage!")];
    }
    if (format === "gzip") cases["with a wrong last byte"] = [cat(data.subarray(0, -1), [7])];
    for (const [name, chunks] of Object.entries(cases)) {
      console.log(format, name);
      console.log("  ", (await run(new DecompressionStream(format), chunks)).toString());
    }
  }
}

async function chunks(): Promise<void> {
  for (const chunk of [5, null, undefined, {}, "text", new DataView(new ArrayBuffer(2)), new Uint16Array(3)]) {
    const stream = new CompressionStream("gzip");
    const read = stream.readable.getReader().read();
    const writer = stream.writable.getWriter();
    writer.closed.catch(() => {});
    read.catch(() => {});
    await writer.write(chunk as never).then(
      () => console.log("wrote", String(chunk)),
      (error: unknown) => console.log(said(error)),
    );
  }
}

export async function main(): Promise<void> {
  for (const format of ["br", undefined, "GZIP"]) {
    for (const Stream of [CompressionStream, DecompressionStream]) {
      try {
        new Stream(format as never);
      } catch (error) {
        console.log(said(error));
      }
    }
  }
  await roundTrips();
  await broken();
  await chunks();

  const body = new Response("a response ".repeat(1000)).body!;
  const piped = body.pipeThrough(new CompressionStream("gzip")).pipeThrough(new DecompressionStream("gzip"));
  console.log((await new Response(piped).text()).length);
  console.log(new CompressionStream("gzip"), new DecompressionStream("deflate"));
  console.log(web.CompressionStream === CompressionStream);
}
