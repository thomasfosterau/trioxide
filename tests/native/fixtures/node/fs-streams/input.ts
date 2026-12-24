// The streams of node:fs, and the open files of node:fs/promises.

import fs from 'node:fs';
import { open } from 'node:fs/promises';
import { once } from 'node:events';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';

const root = fs.mkdtempSync('/tmp/trioxide-fs-streams-');
const at = (path: string) => join(root, path);
const text = (path: string) => fs.readFileSync(at(path), 'utf8');

function describe(error: unknown) {
  const { code, message, name } = error as Error & { code: string };
  console.log(name, message.replaceAll(root, '<root>'), code);
}

/** The names of a stream's events, as they happen. */
function record(stream: NodeJS.EventEmitter, names: string[]) {
  const log: string[] = [];
  for (const name of names) stream.on(name, () => log.push(name));
  return log;
}

async function reading() {
  fs.writeFileSync(at('big'), Buffer.alloc(200_000, 'abc'));
  const stream = fs.createReadStream(at('big'));
  const log = record(stream, ['open', 'ready', 'end', 'close']);
  const sizes: number[] = [];
  for await (const chunk of stream) sizes.push(chunk.length);
  console.log(sizes, log, stream.bytesRead, stream.pending, stream instanceof fs.ReadStream);
  const part = fs.createReadStream(at('big'), { start: 3, end: 12, encoding: 'utf8', highWaterMark: 4 });
  for await (const chunk of part) console.log(chunk);
  const missing = fs.createReadStream(at('nope'));
  missing.on('error', describe);
  await new Promise((resolve) => missing.on('close', resolve));
  for (const options of [{ start: 5, end: 2 }, { start: '5' }, { fd: '5' }]) {
    try {
      fs.createReadStream(at('big'), options as never);
    } catch (error) {
      describe(error);
    }
  }
  const stopped = fs.createReadStream(at('big'));
  await once(stopped, 'data');
  stopped.destroy();
  await once(stopped, 'close');
  console.log(stopped.destroyed, stopped.closed);
}

async function writing() {
  const stream = fs.createWriteStream(at('out'));
  const log = record(stream, ['open', 'ready', 'finish', 'close']);
  stream.write('one ');
  stream.write(Buffer.from('two '));
  stream.write('7468726565', 'hex');
  stream.end('.');
  await once(stream, 'close');
  console.log(log, stream.bytesWritten, text('out'));
  const inside = fs.createWriteStream(at('out'), { flags: 'r+', start: 4 });
  inside.write('TWO');
  await new Promise((resolve) => inside.close(resolve));
  const appending = fs.createWriteStream(at('out'), { flags: 'a', flush: true });
  await new Promise<void>((resolve) => appending.end(' four', resolve));
  console.log(text('out'));
  await pipeline(fs.createReadStream(at('big')), fs.createWriteStream(at('copy')));
  console.log(fs.readFileSync(at('copy')).equals(fs.readFileSync(at('big'))));
  await pipeline(Readable.from(['x', 'y']), fs.createWriteStream(at('xy')));
  console.log(text('xy'));
  await pipeline(Readable.from(['x']), fs.createWriteStream(at('no/no'))).catch(describe);
}

async function handles() {
  const file = await open(at('file'), 'w+');
  file.on('close', () => console.log('closed'));
  console.log(typeof file.fd, await file.write('hello'), await file.write(Buffer.from('J'), 0, 1, 0));
  console.log(await file.writev([Buffer.from(' wor'), Buffer.from('ld\nnext\r\nline')]));
  console.log(await file.read(Buffer.alloc(5), 0, 5, 0));
  console.log(await file.read({ buffer: Buffer.alloc(3), position: 2 }));
  console.log(await file.readv([Buffer.alloc(4)], 1), (await file.stat()).size);
  await file.appendFile('!');
  await file.sync();
  await file.datasync();
  await file.chmod(0o600);
  await file.utimes(1, 2);
  console.log((await file.stat()).mtimeMs, [await file.readFile('utf8')]);
  await file.close();
  await file.close();
  console.log(file.fd);
  await file.read().catch(describe);
  const again = await open(at('file'));
  console.log([await again.readFile('utf8'), await again.readFile('utf8')]);
  await again[Symbol.asyncDispose]();
  console.log(again.fd);
  const lines: string[] = [];
  const read = await open(at('file'));
  for await (const line of read.readLines()) lines.push(line);
  console.log(lines, read.fd);
  const web = await open(at('file'));
  let all = '';
  for await (const chunk of web.readableWebStream()) all += Buffer.from(chunk as Uint8Array).toString();
  await web.close();
  console.log([all]);
  const target = await open(at('through'), 'w');
  await pipeline(Readable.from(['a', 'b', 'c']), target.createWriteStream());
  console.log(target.fd, text('through'));
}

export async function main() {
  try {
    for (const part of [reading, writing, handles]) {
      console.log(`# ${part.name}`);
      await part();
    }
  } finally {
    fs.rmSync(root, { recursive: true });
  }
}
