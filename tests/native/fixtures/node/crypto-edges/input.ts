// Corner cases of node:crypto and crypto.subtle: conversions, checks and the messages of errors.
import * as crypto from 'node:crypto';
import { inspect } from 'node:util';

type Any = any;
const c = crypto as Any;
const subtle = crypto.webcrypto.subtle as Any;

function show(value: unknown): string {
  if (value instanceof ArrayBuffer) return `ArrayBuffer ${Buffer.from(value).toString('hex')}`;
  if (Buffer.isBuffer(value)) return `Buffer ${value.toString('hex')}`;
  return inspect(value, { depth: 3, breakLength: 200 });
}

function failure(error: Any): string {
  return `${error?.constructor?.name} ${error?.name} ${error?.code}: ${String(error?.message).split('\n')[0]}`;
}

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, show(run()));
  } catch (error) {
    console.log(name, 'threw', failure(error));
  }
}

async function later(name: string, run: () => unknown) {
  try {
    console.log(name, show(await run()));
  } catch (error) {
    console.log(name, 'rejected', failure(error));
  }
}

const key = Buffer.alloc(16, 1);
const iv = Buffer.alloc(16, 2);

function hashes() {
  for (const args of [[], [1], ['nope'], ['sha256', { outputLength: 10 }], ['shake128', { outputLength: 5 }],
    ['shake256', { outputLength: 0 }], ['SHA-512/256'], ['sha256', { outputLength: -1 }], ['rsa-sha1'], ['RIPEMD160']])
    attempt(`createHash ${show(args)}`, () => c.createHash(...args).update('x').digest('hex'));
  attempt('update number', () => c.createHash('md5').update(1));
  attempt('update encoding', () => c.createHash('md5').update('616263', 'hex').digest('base64url'));
  attempt('update view', () => c.createHash('md5').update(new Uint16Array([1, 2])).digest('latin1').length);
  attempt('digest twice', () => {
    const hash = c.createHash('md5');
    hash.digest();
    return hash.digest();
  });
  attempt('update after digest', () => {
    const hash = c.createHash('md5');
    hash.digest();
    return hash.update('x');
  });
  attempt('copy', () => {
    const hash = c.createHash('sha1').update('a');
    const copy = hash.copy();
    return [hash.update('b').digest('hex'), copy.digest('hex')];
  });
  attempt('copy after digest', () => {
    const hash = c.createHash('sha1');
    hash.digest();
    return hash.copy();
  });
  attempt('without new', () => c.Hash('sha1').update('q').digest('hex'));
  attempt('hash()', () => [c.hash('sha1', 'x'), c.hash('sha1', Buffer.from('x'), 'base64'), c.hash('sha1', 'x', 'buffer').length]);
  attempt('hash() wrong', () => c.hash('sha1', 1));
  attempt('hash() encoding', () => c.hash('sha1', 'x', 1));
  attempt('hash() unknown', () => c.hash('nope', 'x'));
  attempt('hmac', () => c.createHmac('sha256', 'key').update('x').digest('hex'));
  attempt('hmac twice', () => {
    const hmac = c.createHmac('sha256', key);
    return [hmac.digest('hex').length, hmac.digest('hex'), hmac.digest()];
  });
  attempt('hmac key', () => c.createHmac('sha256', 1));
  attempt('hmac no key', () => c.createHmac('sha256'));
  attempt('hmac name', () => c.createHmac('nope', 'k'));
  attempt('hmac type', () => c.createHmac(1, 'k'));
  attempt('hmac update after', () => {
    const hmac = c.createHmac('sha256', key);
    hmac.digest();
    return hmac.update('x');
  });
  attempt('names', () => [c.createHash.name, c.createHash.length, c.Hmac.length, c.hash.length]);
}

function ciphers() {
  attempt('cbc', () => {
    const cipher = c.createCipheriv('aes-128-cbc', key, iv);
    return cipher.update('some text', 'utf8', 'hex') + cipher.final('hex');
  });
  for (const args of [[], ['nope', key, iv], ['aes-128-cbc', 'short', iv], ['aes-128-cbc', key, 'short'],
    ['aes-128-cbc', key, null], ['aes-128-ecb', key, null], ['aes-128-ecb', key, iv], [1, key, iv],
    ['aes-128-cbc', 1, iv], ['aes-128-gcm', key, Buffer.alloc(0)], 
    ['aes-128-gcm', key, iv, { authTagLength: 17 }], ['chacha20-poly1305', Buffer.alloc(32), Buffer.alloc(13)]])
    attempt(`createCipheriv ${show(args)}`, () => c.createCipheriv(...args).constructor.name);
  attempt('padding', () => {
    const cipher = c.createCipheriv('aes-128-cbc', key, iv);
    cipher.setAutoPadding(false);
    cipher.update('abc');
    return cipher.final();
  });
  attempt('bad decrypt', () => {
    const cipher = c.createDecipheriv('aes-128-cbc', key, iv);
    cipher.update(Buffer.alloc(16));
    return cipher.final();
  });
  attempt('wrong length', () => {
    const cipher = c.createDecipheriv('aes-128-cbc', key, iv);
    cipher.update(Buffer.alloc(7));
    return cipher.final();
  });
  attempt('final twice', () => {
    const cipher = c.createCipheriv('aes-128-cbc', key, iv);
    cipher.final();
    return cipher.final();
  });
  attempt('update after final', () => {
    const cipher = c.createCipheriv('aes-128-cbc', key, iv);
    cipher.final();
    return cipher.update('x');
  });
  attempt('encodings', () => {
    const cipher = c.createCipheriv('aes-128-cbc', key, iv);
    cipher.update('x', 'utf8', 'hex');
    return cipher.update('x', 'utf8', 'base64');
  });
  attempt('gcm', () => {
    const cipher = c.createCipheriv('aes-128-gcm', key, iv);
    cipher.setAAD(Buffer.from('more'));
    const data = Buffer.concat([cipher.update('text'), cipher.final()]);
    const tag = cipher.getAuthTag();
    const back = c.createDecipheriv('aes-128-gcm', key, iv);
    back.setAAD(Buffer.from('more')).setAuthTag(tag);
    return [data.toString('hex'), tag.toString('hex'), back.update(data, undefined, 'utf8') + back.final('utf8')];
  });
  attempt('gcm wrong tag', () => {
    const cipher = c.createDecipheriv('aes-128-gcm', key, iv);
    cipher.setAuthTag(Buffer.alloc(16));
    cipher.update('text');
    return cipher.final();
  });
  attempt('gcm no tag', () => c.createDecipheriv('aes-128-gcm', key, iv).final());
  attempt('gcm tag length', () => c.createDecipheriv('aes-128-gcm', key, iv).setAuthTag(Buffer.alloc(3)));
  attempt('gcm tag early', () => c.createCipheriv('aes-128-gcm', key, iv).getAuthTag());
  attempt('cbc tag', () => c.createCipheriv('aes-128-cbc', key, iv).getAuthTag());
  attempt('update number', () => c.createCipheriv('aes-128-cbc', key, iv).update(1));
  for (const args of [['aes-256-gcm'], ['nope'], [undefined], ['aes-128-cbc', { keyLength: 3 }], ['aes-128-cbc', { ivLength: 16 }],
    [418], ['AES-256-CTR'], ['chacha20-poly1305', { ivLength: 11 }]])
    attempt(`getCipherInfo ${show(args)}`, () => c.getCipherInfo(...args));
}

function derived() {
  attempt('pbkdf2', () => c.pbkdf2Sync('p', 's', 3, 20, 'sha512'));
  for (const args of [['p', 's', 0, 20, 'sha1'], ['p', 's', 1, -1, 'sha1'], ['p', 's', 1, 20, 'nope'], ['p', 's', 1, 20],
    [1, 's', 1, 20, 'sha1'], ['p', 's', '1', 20, 'sha1'], ['p', 's', 1.5, 20, 'sha1'], ['p', 's', 1, 0, 'sha1']])
    attempt(`pbkdf2Sync ${show(args)}`, () => c.pbkdf2Sync(...args));
  attempt('pbkdf2 callback', () => c.pbkdf2('p', 's', 1, 20, 'sha1'));
  attempt('scrypt', () => c.scryptSync('p', 's', 20));
  for (const args of [['p', 's', 20, { N: 3 }], ['p', 's', 20, { N: 2, cost: 2 }], ['p', 's', 20, { maxmem: 10 }],
    ['p', 's', -1], [undefined, 's', 1], ['p', 's', 8, { N: 2, r: 1, p: 1 }], ['p', 's', 8, { cost: 4, blockSize: 2, parallelization: 2 }]])
    attempt(`scryptSync ${show(args)}`, () => c.scryptSync(...args));
  attempt('hkdf', () => c.hkdfSync('sha256', 'k', 's', 'i', 10));
  for (const args of [['nope', 'k', 's', 'i', 10], ['sha256', 'k', 's', 'i', 9000], ['sha256', 'k', 's', Buffer.alloc(1025), 10],
    ['sha256', 1, 's', 'i', 10], ['sha256', 'k', 's', 'i', -1], ['sha256', '', '', '', 3], ['sha256', 'k', 's', 'i', 0]])
    attempt(`hkdfSync ${show(args).length}`, () => c.hkdfSync(...args));
}

function randoms() {
  for (const args of [[-1], ['1'], [2 ** 32], [NaN], [0], [1.5]]) attempt(`randomBytes ${show(args)}`, () => c.randomBytes(...args).length);
  attempt('randomBytes callback', () => c.randomBytes(1, 1));
  for (const args of [[], [0], [5, 5], [6, 5], [0, 2 ** 48], [1.5], ['a'], [2 ** 60], [0, 1]])
    attempt(`randomInt ${show(args)}`, () => c.randomInt(...args));
  attempt('randomFillSync', () => c.randomFillSync(new Uint8Array(3), 1).length);
  for (const args of [[1], [Buffer.alloc(3), 4], [Buffer.alloc(3), 1, 3], [Buffer.alloc(3), -1], [new ArrayBuffer(3)]])
    attempt(`randomFillSync ${show(args)}`, () => c.randomFillSync(...args).byteLength);
  attempt('getRandomValues', () => c.getRandomValues(new Uint32Array(2)).length);
  attempt('getRandomValues float', () => c.getRandomValues(new Float32Array(2)));
  attempt('getRandomValues large', () => c.getRandomValues(new Uint8Array(65537)));
  attempt('getRandomValues web', () => (globalThis.crypto as Any).getRandomValues());
  attempt('getRandomValues this', () => (globalThis.crypto as Any).getRandomValues.call({}, new Uint8Array(1)));
  attempt('randomUUID', () => /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(c.randomUUID()));
  attempt('randomUUID options', () => c.randomUUID({ disableEntropyCache: 1 }));
  attempt('randomUUID argument', () => c.randomUUID(1));
  attempt('timingSafeEqual', () => [c.timingSafeEqual(key, key), c.timingSafeEqual(key, iv)]);
  attempt('timingSafeEqual lengths', () => c.timingSafeEqual(key, Buffer.alloc(1)));
  attempt('timingSafeEqual types', () => c.timingSafeEqual(key, 'x'));
}

function keys() {
  const secret = c.createSecretKey('a secret', 'utf8');
  attempt('secret', () => [secret.type, secret.symmetricKeySize, secret.asymmetricKeyType, secret.export(), secret.export({ format: 'jwk' })]);
  attempt('inspect', () => [Object.prototype.toString.call(secret), Object.keys(secret)]);
  attempt('export wrong', () => secret.export({ format: 'pem' }));
  attempt('export type', () => secret.export(1));
  attempt('empty secret', () => c.createSecretKey(Buffer.alloc(0)).symmetricKeySize);
  attempt('wrong secret', () => c.createSecretKey(1));
  attempt('equals', () => [secret.equals(c.createSecretKey(Buffer.from('a secret'))), secret.equals(c.createSecretKey('other', 'utf8'))]);
  attempt('equals wrong', () => secret.equals(1));
  attempt('new KeyObject', () => new c.KeyObject('secret', 1));
  attempt('new KeyObject type', () => new c.KeyObject('nope', 1));
  attempt('KeyObject.from', () => c.KeyObject.from(1));
  for (const args of [['aes', { length: 128 }], ['aes', { length: 100 }], ['hmac', { length: 9 }], ['hmac', { length: 1 }], ['nope', {}],
    ['aes'], [1, {}], ['hmac', { length: 'a' }]])
    attempt(`generateKeySync ${show(args)}`, () => c.generateKeySync(...args).symmetricKeySize);

  const pair = c.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  attempt('pair', () => [pair.privateKey.type, pair.publicKey.type, pair.privateKey.asymmetricKeyDetails, pair.publicKey.asymmetricKeyType]);
  attempt('sizes', () => pair.publicKey.symmetricKeySize);
  attempt('formats', () => {
    const pem = pair.privateKey.export({ format: 'pem', type: 'sec1' });
    const der = pair.publicKey.export({ format: 'der', type: 'spki' });
    return [pem.split('\n')[0], der.length, c.createPrivateKey(pem).equals(pair.privateKey),
      c.createPublicKey({ key: der, format: 'der', type: 'spki' }).equals(pair.publicKey),
      c.createPublicKey(pem).equals(pair.publicKey), Object.keys(pair.privateKey.export({ format: 'jwk' }))];
  });
  for (const options of [undefined, {}, { format: 'pem' }, { format: 'pem', type: 'pkcs1' }, { format: 'nope', type: 'pkcs8' },
    { format: 'der', type: 'pkcs8', cipher: 'aes-128-cbc' }, { format: 'pem', type: 'pkcs8', cipher: 'nope', passphrase: 'x' },
    { format: 'pem', type: 'pkcs8', passphrase: 'x' }, { format: 'der', type: 'sec1', cipher: 'aes-128-cbc', passphrase: 'x' }])
    attempt(`export ${show(options)}`, () => typeof pair.privateKey.export(options));
  attempt('encrypted', () => {
    const pem = pair.privateKey.export({ format: 'pem', type: 'pkcs8', cipher: 'aes-256-cbc', passphrase: 'secret' });
    return [pem.split('\n')[0], c.createPrivateKey({ key: pem, passphrase: 'secret' }).equals(pair.privateKey)];
  });
  attempt('encrypted wrong', () => {
    const pem = pair.privateKey.export({ format: 'pem', type: 'pkcs8', cipher: 'aes-256-cbc', passphrase: 'secret' });
    return c.createPrivateKey({ key: pem });
  });
  for (const args of [[], ['nope'], [{}], [{ key: 'x', format: 'der' }], ...['pkcs8', 'sec1'].flatMap((type) => ['000000', '', '30', '3000', '3003020100', '300501', '020100', '3082'].map((bytes) => [{ key: Buffer.from(bytes, 'hex'), format: 'der', type }])),
    [secret], [pair.publicKey], [{ key: {}, format: 'jwk' }], [{ key: { kty: 'EC' }, format: 'jwk' }], [1],
    [{ key: { kty: 'nope' }, format: 'jwk' }]])
    attempt(`createPrivateKey ${args.map((arg) => (arg instanceof c.KeyObject ? arg.type : show(arg)))}`, () => c.createPrivateKey(...args).type);
  attempt('createPublicKey of private', () => c.createPublicKey(pair.privateKey).type);
  attempt('createPublicKey of public', () => c.createPublicKey(pair.publicKey).type);
  for (const args of [[], ['nope', {}], ['rsa'], ['rsa', {}], ['ec', { namedCurve: 'nope' }], ['ec', {}], ['ed25519', 1],
    ['ed25519', { publicKeyEncoding: { format: 'pem' } }], ['rsa', { modulusLength: 'x' }], ['dsa', {}], ['dh', {}],
    ['rsa', { modulusLength: 512, publicExponent: 4 }]])
    attempt(`generateKeyPairSync ${show(args)}`, () => Object.keys(c.generateKeyPairSync(...args)));
  attempt('generateKeyPair callback', () => c.generateKeyPair('ed25519', {}));

  const signature = c.sign('sha256', 'data', pair.privateKey);
  attempt('sign', () => [c.verify('sha256', 'data', pair.publicKey, signature), c.verify('sha256', 'other', pair.publicKey, signature)]);
}

function signatures() {
  const pair = c.generateKeyPairSync('ec', { namedCurve: 'secp384r1' });
  const data = Buffer.from('data');
  attempt('ieee', () => {
    const own = c.sign('sha256', data, { key: pair.privateKey, dsaEncoding: 'ieee-p1363' });
    return [own.length, c.verify('sha256', data, { key: pair.publicKey, dsaEncoding: 'ieee-p1363' }, own),
      c.verify('sha256', data, pair.publicKey, own)];
  });
  attempt('dsaEncoding', () => c.sign('sha256', data, { key: pair.privateKey, dsaEncoding: 'nope' }));
  attempt('sign with public', () => c.sign('sha256', data, pair.publicKey));
  attempt('sign unknown', () => c.sign('nope', data, pair.privateKey));
  attempt('sign without key', () => c.sign('sha256', data));
  attempt('sign type', () => c.sign('sha256', 1, pair.privateKey));
  attempt('verify type', () => c.verify('sha256', data, pair.publicKey, 1));
  attempt('Sign', () => {
    const sign = c.createSign('SHA256');
    sign.update('da').update('ta');
    const own = sign.sign(pair.privateKey, 'hex');
    return c.createVerify('sha256').update('data').verify(pair.publicKey, own, 'hex');
  });
  attempt('Sign unknown', () => c.createSign('nope'));
  attempt('Sign no key', () => c.createSign('sha256').sign());
  attempt('Sign twice', () => {
    const sign = c.createSign('sha256').update('x');
    sign.sign(pair.privateKey);
    return sign.sign(pair.privateKey);
  });
  const edwards = c.generateKeyPairSync('ed25519');
  attempt('ed25519', () => {
    const own = c.sign(null, data, edwards.privateKey);
    return [own.length, c.verify(null, data, edwards.publicKey, own), c.verify(undefined, data, edwards.publicKey, own)];
  });
  attempt('ed25519 digest', () => c.sign('sha256', data, edwards.privateKey));
  attempt('ed25519 Sign', () => c.createSign('sha256').update('x').sign(edwards.privateKey));

  const rsa = c.generateKeyPairSync('rsa', { modulusLength: 1024 });
  attempt('rsa', () => [rsa.publicKey.asymmetricKeyDetails, c.publicEncrypt(rsa.publicKey, data).length,
    c.privateDecrypt(rsa.privateKey, c.publicEncrypt(rsa.publicKey, data)).toString(),
    c.publicDecrypt(rsa.publicKey, c.privateEncrypt(rsa.privateKey, data)).toString()]);
  attempt('rsa pss', () => {
    const options = { padding: c.constants.RSA_PKCS1_PSS_PADDING, saltLength: 7 };
    const own = c.sign('sha256', data, { key: rsa.privateKey, ...options });
    return [c.verify('sha256', data, { key: rsa.publicKey, ...options }, own),
      c.verify('sha256', data, { key: rsa.publicKey, ...options, saltLength: 8 }, own),
      c.verify('sha256', data, { key: rsa.publicKey, ...options, saltLength: c.constants.RSA_PSS_SALTLEN_AUTO }, own)];
  });
  attempt('rsa salt', () => c.sign('sha256', data, { key: rsa.privateKey, saltLength: 'x' }));
  attempt('rsa padding', () => c.sign('sha256', data, { key: rsa.privateKey, padding: 'x' }));
  attempt('rsa too long', () => c.publicEncrypt(rsa.publicKey, Buffer.alloc(200)));
  attempt('rsa oaep', () => c.privateDecrypt({ key: rsa.privateKey, oaepHash: 'sha256', oaepLabel: Buffer.from('l') },
    c.publicEncrypt({ key: rsa.publicKey, oaepHash: 'sha256', oaepLabel: Buffer.from('l') }, data)).toString());
  attempt('rsa oaep wrong', () => c.privateDecrypt(rsa.privateKey, Buffer.alloc(128, 1)));
  attempt('rsa oaepHash', () => c.publicEncrypt({ key: rsa.publicKey, oaepHash: 'nope' }, data));
  attempt('decrypt with public', () => c.privateDecrypt(rsa.publicKey, data));

  attempt('ecdh', () => {
    const [one, two] = [c.createECDH('prime256v1'), c.createECDH('prime256v1')];
    one.setPrivateKey(Buffer.alloc(32, 5));
    two.setPrivateKey('07'.repeat(32), 'hex');
    return [one.getPublicKey('hex', 'compressed'), one.computeSecret(two.getPublicKey(), null, 'hex'), two.computeSecret(one.getPublicKey(), 'hex', 'hex'),
      c.ECDH.convertKey(one.getPublicKey(), 'prime256v1', undefined, 'hex', 'hybrid')];
  });
  attempt('ecdh curve', () => c.createECDH('nope'));
  attempt('ecdh wrong key', () => c.createECDH('prime256v1').computeSecret(Buffer.alloc(3)));
  attempt('ecdh no key', () => c.createECDH('prime256v1').getPublicKey());
  attempt('ecdh private', () => c.createECDH('prime256v1').setPrivateKey(Buffer.alloc(32)));
  attempt('diffieHellman', () => c.diffieHellman({ privateKey: pair.privateKey, publicKey: edwards.publicKey }));
  attempt('diffieHellman none', () => c.diffieHellman({ privateKey: pair.privateKey }));
  attempt('diffieHellman self', () => c.diffieHellman(pair).length);
}

async function web() {
  attempt('subtle', () => [subtle, crypto.webcrypto, Object.keys(Object.getPrototypeOf(subtle)), subtle.digest.length, subtle.digest.name]);
  attempt('new SubtleCrypto', () => new (globalThis as Any).SubtleCrypto());
  attempt('new CryptoKey', () => new (globalThis as Any).CryptoKey());
  await later('this', () => subtle.digest.call({}, 'SHA-1', key));
  for (const args of [[], ['SHA-1'], ['sha-1', key], ['nope', key], [{ name: 'SHA-256' }, key], [{}, key], [Symbol('x'), key], ['SHA-1', 'x'],
    ['SHA-1', new Uint8Array(new SharedArrayBuffer(2))], ['SHA-1', new SharedArrayBuffer(2)], ['SHA-1', new DataView(new ArrayBuffer(3), 1)], [null, key]])
    await later(`digest ${show(args)}`, () => subtle.digest(...args));

  const aes = await subtle.importKey('raw', key, 'AES-CBC', true, ['encrypt', 'decrypt', 'encrypt']);
  attempt('key', () => [aes, aes.algorithm, aes.usages, aes.algorithm === aes.algorithm, Object.prototype.toString.call(aes)]);
  for (const args of [['raw', key, 'AES-CBC', true, []], ['raw', Buffer.alloc(5), 'AES-GCM', true, ['encrypt']], ['nope', key, 'AES-CBC', true, []],
    ['raw', key, 'AES-CBC', true, ['sign']], ['raw', key, 'AES-CBC', true, ['nope']], ['raw', key, 'AES-CBC', true, 1], ['raw', key, 'HMAC', true, ['sign']],
    ['raw', key, { name: 'HMAC', hash: 'nope' }, true, ['sign']], ['raw', key, { name: 'HMAC', hash: 'SHA-1', length: 7 }, true, ['sign']],
    ['raw', key, { name: 'HMAC', hash: 'SHA-1', length: 64 }, true, ['sign']], ['spki', key, 'AES-CBC', true, ['encrypt']],
    ['raw', key, 'PBKDF2', true, ['deriveBits']], ['raw', key, 'HKDF', false, ['sign']], ['raw', key, 'ECDSA', true, ['verify']],
    ['raw', key, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']], ['raw', key, 'Ed25519', true, ['verify']],
    ['raw', key, { name: 'ECDSA', namedCurve: 'nope' }, true, ['verify']], ['spki', key, { name: 'RSA-PSS', hash: 'SHA-1' }, true, ['verify']],
    ['jwk', {}, 'AES-CBC', true, ['encrypt']], ['jwk', { kty: 'EC' }, 'AES-CBC', true, ['encrypt']], ['jwk', 1, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct' }, 'AES-CBC', true, ['encrypt']], ['jwk', { kty: 'oct', k: 'AAAA' }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct', k: 'AQEBAQEBAQEBAQEBAQEBAQ', alg: 'A256CBC' }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct', k: 'AQEBAQEBAQEBAQEBAQEBAQ', use: 'sig' }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct', k: 'AQEBAQEBAQEBAQEBAQEBAQ', ext: false }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct', k: 'AQEBAQEBAQEBAQEBAQEBAQ', key_ops: ['decrypt'] }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'oct', k: 'AQEBAQEBAQEBAQEBAQEBAQ', key_ops: ['encrypt', 'encrypt'] }, 'AES-CBC', true, ['encrypt']],
    ['jwk', { kty: 'OKP', crv: 'Ed25519', x: 'AA' }, 'Ed25519', true, ['verify']], ['jwk', { kty: 'EC', crv: 'P-384' }, { name: 'ECDH', namedCurve: 'P-256' }, true, []]])
    await later(`importKey ${show(args)}`, () => subtle.importKey(...args));

  await later('encrypt', () => subtle.encrypt({ name: 'aes-cbc', iv }, aes, Buffer.from('text')));
  await later('encrypt iv', () => subtle.encrypt({ name: 'AES-CBC', iv: key.subarray(1) }, aes, key));
  await later('encrypt no iv', () => subtle.encrypt('AES-CBC', aes, key));
  await later('encrypt other', () => subtle.encrypt({ name: 'AES-GCM', iv }, aes, key));
  await later('encrypt key', () => subtle.encrypt({ name: 'AES-CBC', iv }, {}, key));
  await later('decrypt wrong', () => subtle.decrypt({ name: 'AES-CBC', iv }, aes, key));
  await later('sign with aes', () => subtle.sign('HMAC', aes, key));
  await later('export', () => subtle.exportKey('jwk', aes));
  await later('export raw', () => subtle.exportKey('raw', aes));
  await later('export spki', () => subtle.exportKey('spki', aes));
  const hidden = await subtle.importKey('raw', key, { name: 'AES-GCM' }, false, ['decrypt', 'encrypt']);
  await later('export hidden', () => subtle.exportKey('raw', hidden));
  for (const parameters of [{ iv }, { iv, tagLength: 32 }, { iv, tagLength: 33 }, { iv, additionalData: key }, { iv, tagLength: 300 }, { iv: Buffer.alloc(12) }])
    await later(`gcm ${show(parameters)}`, () => subtle.encrypt({ name: 'AES-GCM', ...parameters }, hidden, key));
  await later('gcm small', () => subtle.decrypt({ name: 'AES-GCM', iv }, hidden, Buffer.alloc(3)));
  const counting = await subtle.importKey('raw', key, 'AES-CTR', false, ['encrypt']);
  for (const length of [64, 0, 129, 256, NaN, 1n, 3])
    await later(`ctr ${show(length)}`, () => subtle.encrypt({ name: 'AES-CTR', counter: iv, length }, counting, Buffer.alloc(40)));

  const base = await subtle.importKey('raw', Buffer.from('password'), 'PBKDF2', false, ['deriveBits', 'deriveKey']);
  const stretch = { name: 'PBKDF2', salt: iv, iterations: 2, hash: 'SHA-256' };
  for (const length of [128, 7, null, undefined, 0])
    await later(`deriveBits ${length}`, () => subtle.deriveBits(stretch, base, length).then((bits: ArrayBuffer) => bits.byteLength < 100 ? bits : bits.byteLength));
  await later('no iterations', () => subtle.deriveBits({ ...stretch, iterations: 0 }, base, 8));
  await later('hash as object', () => subtle.deriveBits({ ...stretch, hash: { name: 'sha-1' } }, base, 8));
  await later('deriveKey', async () => subtle.exportKey('jwk', await subtle.deriveKey(stretch, base, { name: 'HMAC', hash: 'SHA-256' }, true, ['sign'])).then((jwk: Any) => jwk.k.length));
  await later('deriveKey aes', async () => subtle.exportKey('raw', await subtle.deriveKey(stretch, base, { name: 'AES-GCM', length: 192 }, true, ['encrypt'])));
  await later('deriveKey length', () => subtle.deriveKey(stretch, base, { name: 'AES-GCM', length: 100 }, true, ['encrypt']));
  await later('deriveKey usages', () => subtle.deriveKey(stretch, base, { name: 'AES-GCM', length: 128 }, true, []));

  for (const args of [[{ name: 'AES-CBC', length: 128 }, true, ['encrypt']], [{ name: 'AES-CBC', length: 129 }, true, ['encrypt']],
    [{ name: 'AES-CBC' }, true, ['encrypt']], [{ name: 'AES-KW', length: 256 }, false, ['wrapKey']], [{ name: 'HMAC', hash: 'SHA-512' }, true, ['verify', 'sign']],
    [{ name: 'HMAC', hash: 'SHA-1', length: 0 }, true, ['sign']], [{ name: 'AES-CBC', length: 128 }, true, []], ['PBKDF2', true, ['deriveBits']],
    [{ name: 'ECDH', namedCurve: 'P-256' }, true, ['deriveBits']], [{ name: 'ECDH', namedCurve: 'P-256' }, true, []], [{ name: 'ECDSA', namedCurve: 'P-384' }, false, ['sign']],
    ['Ed25519', true, ['sign', 'verify']], ['X25519', false, ['deriveBits']], ['X25519', false, ['sign']],
    [{ name: 'RSA-OAEP', modulusLength: 1024, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-1' }, true, ['encrypt', 'unwrapKey']],
    [{ name: 'RSA-PSS', modulusLength: 1024, publicExponent: new Uint8Array([1, 0, 0]), hash: 'SHA-1' }, true, ['sign']],
    [{ name: 'RSA-PSS', modulusLength: 1024, publicExponent: new Uint8Array([1, 0, 0, 0, 0, 1]), hash: 'SHA-1' }, true, ['sign']]])
    await later(`generateKey ${show(args)}`, () => subtle.generateKey(...args));

  const wrapping = await subtle.importKey('raw', key, 'AES-KW', false, ['wrapKey', 'unwrapKey']);
  await later('wrap', () => subtle.wrapKey('raw', aes, wrapping, 'AES-KW'));
  await later('wrap jwk', async () => {
    const wrapped = await subtle.wrapKey('jwk', aes, wrapping, 'AES-KW');
    return subtle.unwrapKey('jwk', wrapped, wrapping, 'AES-KW', 'AES-CBC', true, ['encrypt', 'decrypt']);
  });
  await later('unwrap wrong', () => subtle.unwrapKey('raw', Buffer.alloc(24), wrapping, 'AES-KW', 'AES-CBC', true, ['encrypt']));
  await later('wrap with aes', () => subtle.wrapKey('raw', aes, aes, { name: 'AES-CBC', iv }));

  const secret = await subtle.importKey('raw', key, { name: 'HMAC', hash: 'SHA-256' }, true, ['sign', 'verify']);
  await later('hmac', () => subtle.sign('HMAC', secret, key));
  await later('hmac verify', async () => [await subtle.verify('HMAC', secret, await subtle.sign('HMAC', secret, key), key), await subtle.verify('HMAC', secret, key, key)]);
  attempt('KeyObject.from', () => c.KeyObject.from(secret).export().toString('hex'));
  attempt('structuredClone', () => structuredClone(secret).algorithm);
  const held = c.createSecretKey(key);
  for (const args of [['AES-CBC', true, ['encrypt']], ['PBKDF2', false, ['deriveBits']], ['PBKDF2', true, ['deriveBits']], ['nope', true, []],
    [{ name: 'HMAC', hash: 'SHA-1' }, 1, ['sign']], ['Ed25519', true, ['sign']], ['AES-CBC', true, []], ['AES-CBC', true, 1], [], [Symbol('x')]])
    attempt(`toCryptoKey ${show(args)}`, () => held.toCryptoKey(...args));
  const pair = c.generateKeyPairSync('ed25519');
  attempt('toCryptoKey private', () => pair.privateKey.toCryptoKey('Ed25519', true, ['sign']));
  attempt('toCryptoKey public', () => pair.publicKey.toCryptoKey('Ed25519', true, ['verify']));
  attempt('toCryptoKey other', () => pair.publicKey.toCryptoKey('X25519', true, []));
  attempt('toCryptoKey usage', () => pair.publicKey.toCryptoKey('Ed25519', true, ['sign']));
}

export async function main() {
  hashes();
  ciphers();
  derived();
  randoms();
  keys();
  signatures();
  await web();
  attempt('fips', () => [c.getFips(), c.getCurves().includes('prime256v1'), c.getHashes().includes('sha256'), c.getCiphers().includes('aes-128-cbc')]);
  attempt('constants', () => ({ ...c.constants }));
  attempt('engine', () => c.setEngine(1));
}
