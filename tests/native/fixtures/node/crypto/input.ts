// node:crypto: random values, hashes, HMAC, key derivation and symmetric ciphers.

import crypto, { createCipheriv, createDecipheriv, createHash, createHmac, createSecretKey } from 'node:crypto';
import { promisify } from 'node:util';

/** Prints what a call returns, or its error. */
function attempt(name: string, act: () => unknown) {
  try {
    console.log(name, act());
  } catch (error) {
    const { message, ...rest } = error as Error & Record<string, unknown>;
    console.log(name, (error as Error).name, message, ...Object.entries(rest).map(([key, value]) => `${key}=${value}`));
  }
}

/** Bytes that are always the same. */
function bytes(length: number, seed = 1) {
  let state = seed;
  return Buffer.from({ length }, () => (state = (state * 75 + 74) % 65537) & 255);
}

const HASHES = [
  'md5',
  'sha1',
  'sha224',
  'sha256',
  'sha384',
  'sha512',
  'sha512-224',
  'sha512-256',
  'sha3-224',
  'sha3-256',
  'sha3-384',
  'sha3-512',
  'ripemd160',
  'blake2b512',
  'blake2s256',
];
const LENGTHS = [0, 1, 55, 56, 64, 111, 112, 127, 128, 135, 136, 137, 1000];

function hashes() {
  for (const name of HASHES) {
    console.log(name, createHash(name).update('abc').digest('hex'));
    console.log(name, createHmac(name, 'key').update('abc').digest('base64'));
    // Of many lengths, and in chunks.
    const all = createHash(name);
    for (const length of LENGTHS) {
      const data = bytes(length);
      const whole = createHash(name).update(data).digest();
      const split = createHash(name);
      for (let at = 0; at < length; at += 37) split.update(data.subarray(at, at + 37));
      console.log(length, whole.equals(split.digest()));
      all.update(whole).update(createHmac(name, data).update(data).digest());
    }
    console.log(all.digest('base64url'));
  }
  for (const name of ['shake128', 'shake256']) {
    for (const outputLength of [undefined, 0, 5, 300]) {
      console.log(name, createHash(name, { outputLength }).update('abc').digest('hex'));
    }
  }
  const known = crypto.getHashes();
  console.log(known.every((name) => createHash(name).digest().length > 0), known.includes('sha256'));
  for (const name of ['SHA-256', 'sha2-512', 'RSA-SHA1', 'SHA-512/256', 'RIPEMD-160', 'sha384WithRSAEncryption']) {
    console.log(name, createHash(name).digest('hex'));
  }
}

function hashObjects() {
  const hash = createHash('sha256').update('a');
  const copy = hash.copy();
  console.log(hash.update('b').digest('hex'), copy.digest('latin1').length, hash instanceof crypto.Hash);
  attempt('digest', () => hash.digest());
  attempt('update', () => hash.update('a'));
  attempt('copy', () => hash.copy());
  attempt('algorithm', () => createHash('zz'));
  attempt('algorithm', () => createHash(5 as never));
  attempt('length', () => createHash('sha256', { outputLength: 5 }));
  attempt('length', () => createHash('sha256', { outputLength: 32 }).digest('hex'));
  attempt('length', () => createHash('shake128', { outputLength: -1 }));
  attempt('data', () => createHash('md5').update(5 as never));
  attempt('hex', () => createHash('md5').update('abc', 'hex'));
  attempt('encodings', () => createHash('md5').update('ff00', 'hex').update('ÿ', 'latin1').digest('hex'));
  attempt('unknown encoding', () => createHash('md5').update('é', 'zz' as never).digest('zz' as never));
  attempt('views', () => createHash('md5').update(new Uint16Array([1, 2])).update(new DataView(new ArrayBuffer(3))).digest('hex'));
  const hmac = createHmac('md5', createSecretKey(Buffer.from('k'))).update('a');
  console.log(hmac.digest('hex'), hmac.digest('hex') === '', hmac.digest());
  attempt('update', () => hmac.update('a'));
  attempt('hmac', () => createHmac('zz', 'k'));
  attempt('hmac', () => createHmac('md5', undefined as never));
  attempt('hmac', () => createHmac('md5', '6b', { encoding: 'hex' } as never).update('a').digest('hex'));
  attempt('hash', () => crypto.hash('sha1', 'abc'));
  attempt('hash', () => crypto.hash('sha1', Buffer.from('abc'), 'base64'));
  attempt('hash', () => crypto.hash('sha1', 'abc', 'buffer'));
  attempt('hash', () => crypto.hash('zz', 'abc'));
  attempt('hash', () => crypto.hash('sha1', 'abc', 'zz' as never));
  attempt('hash', () => crypto.hash('sha1', 5 as never));
}

function keys() {
  const key = createSecretKey('secret', 'utf8');
  console.log(key.type, key.symmetricKeySize, key.export(), key.export({ format: 'jwk' }));
  console.log(key.equals(createSecretKey(Buffer.from('secret'))), key.equals(createSecretKey(Buffer.from('other'))));
  console.log(key instanceof crypto.KeyObject, Object.prototype.toString.call(key));
  attempt('equals', () => key.equals('a' as never));
  attempt('export', () => key.export({ format: 'zz' } as never));
  attempt('create', () => createSecretKey(5 as never));
  attempt('generate', () => crypto.generateKeySync('hmac', { length: 65 }).symmetricKeySize);
  attempt('generate', () => crypto.generateKeySync('aes', { length: 256 }).symmetricKeySize);
  attempt('generate', () => crypto.generateKeySync('aes', { length: 65 } as never));
  attempt('generate', () => crypto.generateKeySync('hmac', { length: 5 }));
  attempt('generate', () => crypto.generateKeySync('zz' as never, { length: 5 }));
}

function derivation() {
  for (const name of HASHES) {
    console.log(name, crypto.pbkdf2Sync('password', 'salt', 3, 70, name).toString('hex'));
    console.log(name, Buffer.from(crypto.hkdfSync(name, 'key', 'salt', 'info', 70)).toString('hex'));
  }
  const scrypt = (options: crypto.ScryptOptions, length = 40) =>
    crypto.scryptSync('password', 'NaCl', length, options).toString('hex');
  attempt('scrypt', () => scrypt({ N: 16, r: 1, p: 1 }));
  attempt('scrypt', () => scrypt({ cost: 1024, blockSize: 8, parallelization: 2 }));
  attempt('scrypt', () => scrypt({}, 8));
  attempt('scrypt', () => scrypt({ N: 16 }, 0));
  attempt('scrypt', () => scrypt({ N: 3 }));
  attempt('scrypt', () => scrypt({ N: 1 }));
  attempt('scrypt', () => scrypt({ N: 1 << 20 }));
  attempt('scrypt', () => scrypt({ N: 16384, maxmem: 1 << 24 }));
  attempt('scrypt', () => scrypt({ N: 2, cost: 2 }));
  attempt('scrypt', () => scrypt({ N: -2 }));
  attempt('scrypt', () => crypto.scryptSync(5 as never, 'a', 5));
  attempt('pbkdf2', () => crypto.pbkdf2Sync('a', 'b', 0, 1, 'md5'));
  attempt('pbkdf2', () => crypto.pbkdf2Sync('a', 'b', 1, -1, 'md5'));
  attempt('pbkdf2', () => crypto.pbkdf2Sync('a', 'b', 1, 0, 'md5'));
  attempt('pbkdf2', () => crypto.pbkdf2Sync('a', 'b', 1, 1, 'zz'));
  attempt('pbkdf2', () => crypto.pbkdf2Sync('a', 'b', 1, 1, undefined as never));
  attempt('pbkdf2', () => crypto.pbkdf2Sync(5 as never, 'b', 1, 1, 'md5'));
  attempt('hkdf', () => crypto.hkdfSync('md5', 'a', 'b', 'c', 4081));
  attempt('hkdf', () => crypto.hkdfSync('md5', createSecretKey(Buffer.from('a')), '', new Uint8Array(3), 5));
  attempt('hkdf', () => crypto.hkdfSync('zz', 'a', 'b', 'c', 5));
  attempt('hkdf', () => crypto.hkdfSync('md5', 'a', 'b', 'c'.repeat(1025), 5));
  attempt('hkdf', () => crypto.hkdfSync('md5', 5 as never, 'b', 'c', 5));
  attempt('hkdf', () => crypto.hkdfSync('md5', 'a', 5 as never, 'c', 5));
}

const CIPHERS: [string, number, number][] = [];
for (const bits of [128, 192, 256]) {
  CIPHERS.push([`aes-${bits}-ecb`, bits / 8, 0], [`aes-${bits}-cbc`, bits / 8, 16]);
  CIPHERS.push([`aes-${bits}-ctr`, bits / 8, 16], [`aes-${bits}-gcm`, bits / 8, 12]);
}
CIPHERS.push(['aes-256-gcm', 32, 16], ['aes-256-gcm', 32, 1], ['chacha20-poly1305', 32, 12]);

function ciphers() {
  for (const [name, keyLength, ivLength] of CIPHERS) {
    const [key, iv] = [bytes(keyLength, 2), bytes(ivLength, 3)];
    const isTagged = /gcm|poly/.test(name);
    const all = createHash('sha1');
    for (const length of [0, 1, 15, 16, 17, 32, 100, 500]) {
      for (const step of [1, 16, 23, 500]) {
        const data = bytes(length, 4);
        const cipher = createCipheriv(name as 'aes-128-gcm', key, iv);
        if (isTagged) cipher.setAAD(data.subarray(0, 20)).setAAD(data.subarray(0, 3));
        const parts: Buffer[] = [];
        for (let at = 0; at < length; at += step) parts.push(cipher.update(data.subarray(at, at + step)));
        parts.push(cipher.final());
        all.update(parts.map((part) => part.length).join());
        const encrypted = Buffer.concat(parts);
        all.update(encrypted);
        const decipher = createDecipheriv(name as 'aes-128-gcm', key, iv);
        if (isTagged) {
          all.update(cipher.getAuthTag());
          decipher.setAAD(data.subarray(0, 20)).setAAD(data.subarray(0, 3)).setAuthTag(cipher.getAuthTag());
        }
        const back: Buffer[] = [];
        for (let at = 0; at < encrypted.length; at += step) back.push(decipher.update(encrypted.subarray(at, at + step)));
        back.push(decipher.final());
        all.update(back.map((part) => part.length).join());
        if (!Buffer.concat(back).equals(data)) console.log('wrong', name, length, step);
      }
    }
    console.log(name, ivLength, all.digest('hex'));
  }
}

function cipherObjects() {
  const [key, iv, nonce] = [bytes(16, 5), bytes(16, 6), bytes(12, 7)];
  const cbc = () => createCipheriv('aes-128-cbc', key, iv);
  const uncbc = () => createDecipheriv('aes-128-cbc', key, iv);
  const gcm = () => createCipheriv('aes-128-gcm', key, nonce);
  const ungcm = (options?: crypto.CipherGCMOptions) => createDecipheriv('aes-128-gcm', key, nonce, options);
  const text = cbc();
  console.log(text.update('héllo wörld, 16 or more', 'utf8', 'base64') + text.final('base64'));
  const back = uncbc();
  console.log(back.update('Kdq0', 'base64', 'utf8'));
  const encrypted = cbc();
  const hex = encrypted.update('héllo wörld, 16 or more', 'utf8', 'hex') + encrypted.final('hex');
  const decrypted = uncbc();
  console.log(decrypted.update(hex, 'hex', 'utf8') + decrypted.final('utf8'));
  attempt('change', () => {
    const cipher = cbc();
    cipher.update('a', 'utf8', 'hex');
    cipher.setAutoPadding(false).final();
  });
  attempt('padding', () => uncbc().update(bytes(48)).length);
  attempt('bad decrypt', () => {
    const decipher = uncbc();
    decipher.update(bytes(32));
    decipher.final();
  });
  attempt('no padding', () => {
    const decipher = uncbc().setAutoPadding(false);
    return [decipher.update(bytes(32)).length, decipher.final().length];
  });
  attempt('incomplete', () => {
    const decipher = uncbc();
    decipher.update(bytes(5));
    decipher.final();
  });
  attempt('empty', () => uncbc().final());
  attempt('twice', () => {
    const cipher = cbc();
    cipher.final();
    cipher.final();
  });
  attempt('after the end', () => {
    const cipher = cbc();
    cipher.final();
    cipher.update('a');
  });
  attempt('early tag', () => gcm().getAuthTag());
  attempt('no tag', () => ungcm().final());
  attempt('wrong tag', () => ungcm().setAuthTag(Buffer.alloc(16)).final());
  attempt('short tag', () => {
    const cipher = createCipheriv('aes-128-gcm', key, nonce, { authTagLength: 4 });
    cipher.final();
    const tag = cipher.getAuthTag();
    return [tag, ungcm({ authTagLength: 4 }).setAuthTag(tag).final()];
  });
  attempt('tag length', () => ungcm().setAuthTag(Buffer.alloc(5)));
  attempt('tag length', () => ungcm({ authTagLength: 12 }).setAuthTag(Buffer.alloc(16)));
  attempt('tag length', () => ungcm({ authTagLength: 5 }));
  attempt('tag length', () => ungcm({ authTagLength: 'a' as never }));
  attempt('second tag', () => ungcm().setAuthTag(Buffer.alloc(16)).setAuthTag(Buffer.alloc(16)));
  attempt('late data', () => {
    const cipher = gcm();
    cipher.update('a');
    cipher.setAAD(Buffer.alloc(3));
  });
  attempt('unknown', () => createCipheriv('zz', key, iv));
  attempt('key', () => createCipheriv('aes-192-cbc', key, iv));
  attempt('key', () => createCipheriv('aes-192-cbc', 5 as never, iv));
  attempt('iv', () => createCipheriv('aes-128-cbc', key, nonce));
  attempt('iv', () => createCipheriv('aes-128-cbc', key, null));
  attempt('iv', () => createCipheriv('aes-128-ecb', key, iv));
  attempt('iv', () => createCipheriv('aes-128-ecb', key, null).final());
  attempt('iv', () => createCipheriv('aes-128-gcm', key, ''));
  attempt('iv', () => createCipheriv('aes-128-cbc', key, 5 as never));
  attempt('data', () => cbc().update(5 as never));
  for (const name of ['aes-128-cbc', 'AES-256-GCM', 'aes192', 'chacha20-poly1305', 'aes-128-ecb', 419, 'zz']) {
    console.log(name, crypto.getCipherInfo(name as string));
  }
  console.log(crypto.getCipherInfo('aes-128-gcm', { ivLength: 16 }), crypto.getCipherInfo('aes-128-cbc', { keyLength: 5 }));
  console.log(crypto.getCiphers().includes('aes-256-gcm'));
}

function random() {
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
  const uuids = Array.from({ length: 300 }, () => crypto.randomUUID());
  console.log(uuids.every((id) => uuid.test(id)), new Set(uuids).size);
  console.log(crypto.randomBytes(16).length, crypto.randomBytes(0), crypto.randomBytes(16).equals(crypto.randomBytes(16)));
  const ints = Array.from({ length: 2000 }, () => crypto.randomInt(3, 9));
  console.log([...new Set(ints)].sort(), crypto.randomInt(1));
  const partial = crypto.randomFillSync(Buffer.alloc(200), 50, 100);
  console.log(partial.subarray(0, 50).every((byte) => byte === 0), partial.subarray(150).every((byte) => byte === 0));
  console.log(partial.subarray(50, 150).some((byte) => byte !== 0));
  const words = crypto.getRandomValues(new Uint32Array(100));
  console.log(words.some((word) => word > 2 ** 24), crypto.randomFillSync(new ArrayBuffer(3)).byteLength);
  attempt('randomBytes', () => crypto.randomBytes(-1));
  attempt('randomBytes', () => crypto.randomBytes('a' as never));
  attempt('randomInt', () => crypto.randomInt(5, 5));
  attempt('randomInt', () => crypto.randomInt(0.5));
  attempt('randomInt', () => crypto.randomInt(0, 2 ** 50));
  attempt('randomFill', () => crypto.randomFillSync(Buffer.alloc(5), 6));
  attempt('randomFill', () => crypto.randomFillSync(Buffer.alloc(5), 2, 4));
  attempt('randomFill', () => crypto.randomFillSync('a' as never));
  attempt('randomUUID', () => crypto.randomUUID({ disableEntropyCache: 1 as never }));
  attempt('equal', () => crypto.timingSafeEqual(Buffer.from('ab'), new Uint8Array([97, 98])));
  attempt('equal', () => crypto.timingSafeEqual(Buffer.from('ab'), Buffer.from('ac')));
  attempt('equal', () => crypto.timingSafeEqual(Buffer.from('ab'), Buffer.from('a')));
  attempt('equal', () => crypto.timingSafeEqual(Buffer.from('ab'), 'ab' as never));
}

async function callbacks() {
  console.log((await promisify(crypto.randomBytes)(5)).length, await promisify(crypto.randomInt)(0, 1));
  console.log((await promisify(crypto.randomFill)(Buffer.alloc(3))).length);
  console.log(await promisify(crypto.pbkdf2)('a', 'b', 2, 10, 'sha256'));
  console.log(await promisify(crypto.hkdf)('sha256', 'a', 'b', 'c', 10));
  console.log(await promisify(crypto.scrypt)('a', 'b', 10));
  console.log((await promisify(crypto.generateKey)('aes', { length: 128 })).symmetricKeySize);
  await new Promise<void>((resolve) => {
    crypto.scrypt('a', 'b', 10, { N: 16 }, (...values) => {
      console.log(values);
      resolve();
    });
    console.log('first');
  });
  await promisify(crypto.pbkdf2)('a', 'b', 2, 0, 'md5').catch((error) => console.log(error.message));
  attempt('callback', () => crypto.pbkdf2('a', 'b', 1, 1, 'md5', undefined as never));
  attempt('digest', () => crypto.pbkdf2('a', 'b', 1, 1, 'zz', () => {}));
}

export async function main() {
  for (const part of [hashes, hashObjects, keys, derivation, ciphers, cipherObjects, random, callbacks]) {
    console.log(`# ${part.name}`);
    await part();
  }
}
