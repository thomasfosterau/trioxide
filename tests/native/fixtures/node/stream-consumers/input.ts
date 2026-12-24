import { Readable } from 'node:stream';
import consumers, { arrayBuffer, blob, buffer, json, text } from 'node:stream/consumers';

const parts = () => Readable.from([Buffer.from('{"a":'), Buffer.from([0x22, 0xe2, 0x82]), Buffer.from([0xac, 0x22, 0x7d])]);

export async function main(): Promise<void> {
  console.log(await text(parts()), await json(parts()), await buffer(parts()));
  console.log((await arrayBuffer(parts())).byteLength, await (await blob(parts())).text());
  console.log(await text(Readable.from(['a', 'é'])), await buffer(Readable.from(['a', 'é'], { objectMode: true })));
  const web = new ReadableStream({
    start(controller) {
      controller.enqueue(new TextEncoder().encode('web'));
      controller.close();
    },
  });
  console.log(await text(web as never), Object.keys(consumers));
  await json(Readable.from(['{'])).catch((error) => console.log(error.name));
}
