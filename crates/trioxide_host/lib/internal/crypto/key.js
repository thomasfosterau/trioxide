// CryptoKey, whose bytes only the library sees.

import { Buffer } from 'buffer';
import { provide } from 'internal/optional';
import { custom, defineClone, defineInterface, illegalConstructor, invalidThis, showAs } from 'internal/streams/common';

const INTERNAL = Symbol('internal');

let slotsOf;

export class CryptoKey {
  /** `{ type, extractable, algorithm, usages, key }`, whose key is what `internal/crypto/keys`
   * has for a KeyObject. */
  #own;

  static {
    slotsOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(token, own) {
    if (token !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  static #check(value) {
    if (value === null || typeof value !== 'object' || !(#own in value)) throw invalidThis('CryptoKey');
    return value.#own;
  }

  get type() {
    return CryptoKey.#check(this).type;
  }

  get extractable() {
    return CryptoKey.#check(this).extractable;
  }

  get algorithm() {
    return CryptoKey.#check(this).algorithm;
  }

  get usages() {
    return CryptoKey.#check(this).usages;
  }

  [custom](depth, options, inspect) {
    if (depth < 0) return this;
    const { type, extractable, algorithm, usages } = this;
    return showAs('CryptoKey', { type, extractable, algorithm, usages }, depth, options, inspect);
  }
}
Object.defineProperty(CryptoKey.prototype, custom, { enumerable: false });
Object.defineProperty(CryptoKey, 'length', { value: 0, configurable: true });
defineInterface(CryptoKey, ['type', 'extractable', 'algorithm', 'usages']);
provide('isCryptoKey', (value) => value instanceof CryptoKey);
// Keys never change, so nothing can tell a copy from the key.
defineClone(CryptoKey, {
  name: 'CryptoKey',
  clone: (key) => key,
  send(key) {
    const own = slotsOf(key);
    return { ...own, algorithm: structuredClone(own.algorithm), usages: [...own.usages], key: new Uint8Array(own.key) };
  },
  receive: (own) => createCryptoKey({ ...own, key: Buffer.from(own.key.buffer) }),
});

/** The slots of a CryptoKey, or nothing for any other value. */
export const cryptoKeySlots = (value) => slotsOf(value);

export const createCryptoKey = (own) => new CryptoKey(INTERNAL, own);
