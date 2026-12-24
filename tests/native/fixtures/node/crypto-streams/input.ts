// The hashes and ciphers of node:crypto as streams.

import { createCipheriv, createDecipheriv, createHash, createHmac } from 'node:crypto';
import { Readable, Transform, Writable } from 'node:stream';
import { pipeline } from 'node:stream/promises';

function collect() {
  const chunks: Buffer[] = [];
  const stream = new Writable({
    write(chunk, _, callback) {
      chunks.push(chunk);
      callback();
    },
  });
  return { stream, chunks };
}

export async function main() {
  const parts = ['some ', 'text ', 'in parts'];
  const hash = createHash('sha256');
  console.log(hash instanceof Transform);
  await pipeline(Readable.from(parts), hash);
  console.log(hash.read().toString('hex'));
  const written = createHmac('md5', 'key').setEncoding('hex');
  written.on('readable', () => {
    const data = written.read();
    if (data) console.log(data);
  });
  written.write('a');
  written.write('6263', 'hex');
  await new Promise<void>((resolve) => written.on('end', resolve).end());

  const [key, iv] = [Buffer.alloc(32, 1), Buffer.alloc(12, 2)];
  const cipher = createCipheriv('aes-256-gcm', key, iv);
  const encrypted = collect();
  await pipeline(Readable.from(parts), cipher, encrypted.stream);
  console.log(encrypted.chunks, cipher.getAuthTag());
  const decipher = createDecipheriv('aes-256-gcm', key, iv).setAuthTag(cipher.getAuthTag());
  const decrypted = collect();
  await pipeline(Readable.from(encrypted.chunks), decipher, decrypted.stream);
  console.log(Buffer.concat(decrypted.chunks).toString());
  const wrong = createDecipheriv('aes-256-gcm', key, iv).setAuthTag(Buffer.alloc(16));
  await pipeline(Readable.from(encrypted.chunks), wrong, collect().stream).catch((error) => console.log(error.message));
}
