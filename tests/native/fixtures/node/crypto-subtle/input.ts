// The global `crypto`, with secret keys.

import { KeyObject, createHash, webcrypto } from 'node:crypto';

const { subtle } = crypto;
const hex = (data: ArrayBuffer) => Buffer.from(data).toString('hex');
const text = (value: string) => new TextEncoder().encode(value);

async function attempt(name: string, act: () => unknown) {
  try {
    const value = await act();
    console.log(name, value instanceof ArrayBuffer ? hex(value) : value);
  } catch (error) {
    const { message, code } = error as Error & { code: unknown };
    console.log(name, (error as Error).name, message, code, error instanceof DOMException);
  }
}

async function objects() {
  console.log(webcrypto === crypto, crypto, subtle, Object.prototype.toString.call(crypto));
  console.log(Object.keys(Crypto.prototype), Object.keys(SubtleCrypto.prototype), typeof CryptoKey);
  await attempt('constructor', () => new Crypto());
  await attempt('constructor', () => new CryptoKey());
  await attempt('this', () => (0, crypto.randomUUID)());
  await attempt('this', () => subtle.digest.call({} as never, 'SHA-1', text('')));
  await attempt('getRandomValues', () => crypto.getRandomValues(new Float32Array(2) as never));
  await attempt('getRandomValues', () => crypto.getRandomValues(new Uint8Array(65537)));
  await attempt('getRandomValues', () => (crypto.getRandomValues as () => void)());
  const values = new Uint8Array(20);
  console.log(crypto.getRandomValues(values) === values, values.some((value) => value !== 0));
  console.log(crypto.randomUUID().length);
}

async function digests() {
  for (const name of ['SHA-1', 'sha-256', 'SHA-384', 'SHA-512']) {
    await attempt(name, () => subtle.digest(name, text('abc')));
    await attempt(name, () => subtle.digest({ name }, new Uint16Array([1, 2]).buffer));
  }
  await attempt('unknown', () => subtle.digest('MD5', text('abc')));
  await attempt('arguments', () => (subtle.digest as (name: string) => void)('SHA-1'));
  await attempt('data', () => subtle.digest('SHA-1', 'abc' as never));
  await attempt('name', () => subtle.digest({} as never, text('abc')));
  await attempt('name', () => subtle.digest(Symbol('a') as never, text('abc')));
}

async function signatures() {
  const raw = text('a key');
  for (const hash of ['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512']) {
    const key = await subtle.importKey('raw', raw, { name: 'HMAC', hash }, true, ['sign', 'verify']);
    console.log(key, await subtle.exportKey('jwk', key));
    const signature = await subtle.sign('HMAC', key, text('data'));
    console.log(hex(signature), await subtle.verify('HMAC', key, signature, text('data')));
    console.log(await subtle.verify('HMAC', key, signature, text('other')));
    console.log(await subtle.verify('HMAC', key, signature.slice(1), text('data')));
  }
  const algorithm = { name: 'HMAC', hash: 'SHA-256' };
  const made = await subtle.generateKey({ ...algorithm, length: 128 }, false, ['sign', 'sign']);
  console.log(made, (await subtle.generateKey(algorithm, true, ['sign'])).algorithm);
  await attempt('extractable', () => subtle.exportKey('raw', made));
  await attempt('usage', () => subtle.verify('HMAC', made, text(''), text('')));
  await attempt('usages', () => subtle.generateKey(algorithm, true, []));
  await attempt('usages', () => subtle.generateKey(algorithm, true, ['encrypt'] as never));
  await attempt('usages', () => subtle.generateKey(algorithm, true, ['zz'] as never));
  await attempt('usages', () => subtle.generateKey(algorithm, true, 5 as never));
  await attempt('usages', () => subtle.importKey('raw', raw, algorithm, true, []));
  await attempt('hash', () => subtle.importKey('raw', raw, 'HMAC', true, ['sign']));
  await attempt('hash', () => subtle.importKey('raw', raw, { name: 'HMAC', hash: 'zz' }, true, ['sign']));
  await attempt('length', () => subtle.importKey('raw', raw, { ...algorithm, length: 8 }, true, ['sign']));
  await attempt('length', () => subtle.importKey('raw', raw, { ...algorithm, length: 9 }, true, ['sign']));
  await attempt('length', () => subtle.importKey('raw', raw, { ...algorithm, length: -1 }, true, ['sign']));
  await attempt('empty', () => subtle.importKey('raw', new ArrayBuffer(0), algorithm, true, ['sign']));
  await attempt('format', () => subtle.importKey('spki', raw, algorithm, true, ['sign']));
  await attempt('format', () => subtle.importKey('zz' as never, raw, algorithm, true, ['sign']));
}

async function encryption() {
  const data = text('some data that is longer than a block of the cipher');
  const additionalData = text('more');
  const parameters = [
    { name: 'AES-CBC', iv: new Uint8Array(16).fill(1) },
    { name: 'AES-CTR', counter: new Uint8Array(16).fill(255), length: 128 },
    { name: 'AES-CTR', counter: new Uint8Array(16).fill(255), length: 7 },
    { name: 'AES-CTR', counter: new Uint8Array(16).fill(254), length: 2 },
    { name: 'AES-CTR', counter: new Uint8Array(16).fill(3), length: 1 },
    { name: 'AES-GCM', iv: new Uint8Array(12).fill(1) },
    { name: 'AES-GCM', iv: new Uint8Array(20).fill(1), additionalData, tagLength: 96 },
  ];
  for (const algorithm of parameters) {
    for (const length of [16, 24, 32]) {
      const raw = new Uint8Array(length).fill(7);
      const key = await subtle.importKey('raw', raw, algorithm.name, true, ['encrypt', 'decrypt']);
      await attempt(algorithm.name, async () => {
        const encrypted = await subtle.encrypt(algorithm, key, data);
        const decrypted = await subtle.decrypt(algorithm, key, encrypted);
        return [hex(encrypted), new TextDecoder().decode(decrypted)];
      });
    }
  }
  const key = await subtle.generateKey({ name: 'AES-GCM', length: 256 }, true, ['encrypt', 'decrypt']);
  const jwk = await subtle.exportKey('jwk', key);
  console.log(key, { ...jwk, k: jwk.k?.length });
  const gcm = { name: 'AES-GCM', iv: new Uint8Array(12) };
  const cbc = { name: 'AES-CBC', iv: new Uint8Array(16) };
  await attempt('wrong data', () => subtle.decrypt(gcm, key, new Uint8Array(20)));
  await attempt('short data', () => subtle.decrypt(gcm, key, new Uint8Array(5)));
  await attempt('tag', () => subtle.encrypt({ ...gcm, tagLength: 5 }, key, data));
  await attempt('algorithm', () => subtle.encrypt(cbc, key, data));
  await attempt('algorithm', () => subtle.encrypt('AES-GCM', key, data));
  await attempt('algorithm', () => subtle.encrypt('AES-KW', key, data));
  await attempt('iv', () => subtle.encrypt({ ...cbc, iv: new Uint8Array(5) }, key, data));
  await attempt('iv', () => subtle.encrypt({ ...cbc, iv: 'a' } as never, key, data));
  await attempt('counter', () => subtle.encrypt({ name: 'AES-CTR', counter: cbc.iv, length: 0 }, key, data));
  await attempt('key', () => subtle.encrypt(gcm, {} as never, data));
  await attempt('length', () => subtle.generateKey({ name: 'AES-CBC', length: 100 }, true, ['encrypt']));
  await attempt('length', () => subtle.importKey('raw', new Uint8Array(5), 'AES-CBC', true, ['encrypt']));
}

async function webKeys() {
  const jwk = { kty: 'oct', k: 'AAECAwQFBgcICQoLDA0ODw', alg: 'A128CBC', ext: true, key_ops: ['encrypt', 'decrypt'] };
  const load = (changes: object, usages: KeyUsage[] = ['encrypt'], extractable = true) =>
    subtle.importKey('jwk', { ...jwk, ...changes }, 'AES-CBC', extractable, usages);
  const key = await load({});
  console.log(key, hex(await subtle.exportKey('raw', key)), await subtle.exportKey('jwk', key));
  await attempt('alg', () => load({ alg: 'A256CBC' }));
  await attempt('kty', () => load({ kty: undefined }));
  await attempt('kty', () => load({ kty: 'RSA' }));
  await attempt('use', () => load({ use: 'sig' }));
  await attempt('key_ops', () => load({ key_ops: ['decrypt'] }));
  await attempt('key_ops', () => load({ key_ops: ['encrypt', 'encrypt'] }));
  await attempt('ext', () => load({ ext: false }));
  await attempt('k', () => load({ k: undefined }));
  await attempt('k', () => load({ k: 'AAEC', alg: undefined }));
  await attempt('object', () => subtle.importKey('jwk', 'a' as never, 'AES-CBC', true, ['encrypt']));
  console.log(KeyObject.from(key).export().toString('hex'));
}

async function derivation() {
  const [salt, info] = [text('salt'), text('info')];
  const hkdf = { name: 'HKDF', hash: 'SHA-256', salt, info };
  const pbkdf2 = { name: 'PBKDF2', hash: 'SHA-512', salt, iterations: 5 };
  for (const algorithm of [hkdf, pbkdf2]) {
    const { name } = algorithm;
    const base = await subtle.importKey('raw', text('password'), name, false, ['deriveBits', 'deriveKey']);
    console.log(base);
    await attempt(name, () => subtle.deriveBits(algorithm, base, 256));
    await attempt(name, () => subtle.deriveBits(algorithm, base, 0));
    await attempt(name, () => subtle.deriveBits(algorithm, base, 5));
    await attempt(name, () => subtle.deriveBits(algorithm, base, null as never));
    for (const derived of [
      { name: 'AES-GCM', length: 256 },
      { name: 'HMAC', hash: 'SHA-1' },
      { name: 'HMAC', hash: 'SHA-1', length: 40 },
    ]) {
      const usage = derived.name === 'HMAC' ? 'sign' : 'encrypt';
      const key = await subtle.deriveKey(algorithm, base, derived, true, [usage]);
      console.log(key, hex(await subtle.exportKey('raw', key)));
    }
    await attempt('export', () => subtle.exportKey('raw', base));
    await attempt('mismatch', () => subtle.deriveBits(algorithm === hkdf ? pbkdf2 : hkdf, base, 8));
    await attempt('extractable', () => subtle.importKey('raw', salt, name, true, ['deriveBits']));
    await attempt('usage', () => subtle.importKey('raw', salt, name, false, ['sign']));
  }
  const base = await subtle.importKey('raw', salt, 'HKDF', false, ['deriveKey']);
  await attempt('usage', () => subtle.deriveBits(hkdf, base, 8));
  await attempt('too long', () => subtle.deriveKey(hkdf, base, { name: 'HMAC', hash: 'SHA-1', length: 80_000 }, true, ['sign']));
  await attempt('iterations', () => subtle.deriveBits({ ...pbkdf2, iterations: 0 }, base, 8));
}

async function wrapping() {
  const raw = new Uint8Array(32).map((_, index) => index);
  const key = await subtle.importKey('raw', raw, 'AES-GCM', true, ['encrypt']);
  for (const algorithm of [
    { name: 'AES-KW' },
    { name: 'AES-GCM', iv: new Uint8Array(12) },
    { name: 'AES-CBC', iv: new Uint8Array(16) },
  ]) {
    const wrapper = await subtle.importKey('raw', raw.slice(8), algorithm.name, false, ['wrapKey', 'unwrapKey']);
    for (const format of ['raw', 'jwk'] as const) {
      const wrapped = await subtle.wrapKey(format, key, wrapper, algorithm);
      console.log(algorithm.name, format, hex(wrapped));
      const back = await subtle.unwrapKey(format, wrapped, wrapper, algorithm, 'AES-GCM', true, ['encrypt']);
      console.log(hex(await subtle.exportKey('raw', back)) === hex(raw.buffer));
    }
    await attempt('wrong', () =>
      subtle.unwrapKey('raw', new Uint8Array(40), wrapper, algorithm, 'AES-GCM', true, ['encrypt']),
    );
  }
}

export async function main() {
  for (const part of [objects, digests, signatures, encryption, webKeys, derivation, wrapping]) {
    console.log(`# ${part.name}`);
    await part();
  }
  console.log(createHash('sha1').update('done').digest('hex'));
}
