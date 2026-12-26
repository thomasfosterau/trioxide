// Web Crypto of a program that runs as a Cloudflare Worker, which is the engine's.

import { invoke, toEngine, toProgram, global } from 'internal/workers/bridge';
import { define_global } from 'native:global';
import { get, read_bytes } from 'native:workers';

class Crypto {
  #subtle;

  get subtle() {
    this.#subtle ??= toProgram(get(global('crypto'), 'subtle'));
    return this.#subtle;
  }

  getRandomValues(array) {
    // The engine fills a copy, or says what's wrong with it.
    const filled = invoke(global('crypto'), 'getRandomValues', toEngine(array));
    new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(read_bytes(filled));
    return array;
  }

  randomUUID() {
    return invoke(global('crypto'), 'randomUUID');
  }
}
Object.defineProperty(Crypto.prototype, Symbol.toStringTag, { value: 'Crypto', configurable: true });

define_global('Crypto', Crypto);
define_global('crypto', new Crypto(), true);
