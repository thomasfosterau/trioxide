/** What Node 22 can't load: deferred modules, and files as text or bytes. */
import defer * as late from './late.js';
import defer * as never from './never.js';
import text from './notes.txt' with { type: 'text' };
import bytes from './notes.txt' with { type: 'bytes' };
import { log } from './log.js';

function attempt(use: () => unknown) {
  try {
    console.log(use());
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

export async function main() {
  // Only the module that has a top-level `await` has run, as that can't wait.
  console.log(log.splice(0).join(', '));
  console.log(typeof late, Object.prototype.toString.call(late), Reflect.get(late, Symbol.iterator));
  attempt(() => ((late as { value: number }).value = 1));
  console.log(log.length);
  console.log(late.value, log.splice(0).join(', '));
  attempt(() => late.fail());
  console.log(Object.keys(late).join(' '));

  const again = await import.defer('./throws.js');
  console.log(log.length);
  attempt(() => again.value);
  attempt(() => again.value);
  console.log(log.splice(0).join(', '));

  console.log(JSON.stringify(text), bytes instanceof Uint8Array, bytes.length, bytes[0]);
  attempt(() => bytes.fill(1));
  const read = await import('./notes.txt', { with: { type: 'text' } });
  console.log(read.default === text);
  console.log(typeof never, log.length);
}
