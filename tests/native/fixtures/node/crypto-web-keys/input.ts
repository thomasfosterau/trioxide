// `crypto.subtle` with public and private keys.

import { KeyObject, createPrivateKey } from 'node:crypto';

// Keys only for these tests.
const JWK = {
  rsa: {
    kty: 'RSA',
    n:
      'nv8poeLxLP1ATW0fBbBACk6vurBqPrP0vExErRAd7cCdsn9cMwqgswxWVw72JTioOckDsKfXnOA5mnT3d7dItsEXud' +
      'ZunOqSfEGKTSjKSPljfzzxKtsrcxX-uw_KhB3R8pX4gMZaCgq1yLWn5EdW7XGQTPxys9cjtzfBEgSQWabzytJ1OtY1' +
      'HMNT27-xOSdF75563k3q8KdOdDUzzc_fXKawSAr09Elr1renOiey98r0eiOB0Kp87fvbNPJiOIISXZo7H1k71zOknS' +
      'jKgamz7a6E93-nKVUtTaN7xT3YokAPqGPg7xCiEmniVwpvu9bgPOVtpj9tjndVjKREP7t9rQ',
    e: 'AQAB',
    d:
      'ARwJZQEkawqetuuar9DPDENdo-aJ7JjCOHN_zIVe8Bh2q-w07yuVJiq2ijJR3WihI-YXNIBiAiI-b1QpoJg9gFOl9W' +
      'ddq5KnewkqDJJ1oZS78QNdMM4JZkAyYDPNV1FYnwy_iIaEfQAeIfcX44FBRgmTgYtcHDfVc_iGTGM5GVG3c1Fm55P-' +
      '_mX9b8WTFlOA0SepUKN6ipCtxPf8KRCgU-Rs4XIVseXCJHccozBg3twDDCz6DJZ147PT0vhvbFtt1q5BJm-xvsxlHp' +
      '0WKx18qf15NdKiWUl0x2fvoHfQcWffGwKNysZt5mWfJ81P-mg2REWuIVWBne8fyhS6UCRfgQ',
    p:
      'z9oe8FaWnTA86_t3sFnYobL4MLfxVe9qrsFHQ4VUz_B_ChuzYypqcHOnczsLi5TLND4LsJKfWaiJ0eZ0ZmZwQCAgux' +
      '6-o2P1gLXgA7I_zIQLeCZcUhorhHSNdR31eEhHwUyFBQD0aaza5hN3FuHP3xGjiXPR_pHU3uBXxPdXkVU',
    q:
      'w9Pc0Te1khr-qVDJwvr3DRrLt7I7dIOKDrrnVfI1na-m1-DK_UYSdUp6UJAUqC_AvGXgFoYnmvhbKhKjdElh8eYZUJ' +
      'hjQ3aF1hdPDljvoA4hobxTv9UOYXYquA9WyyTNekYLMQRggdLLUUxFGlCXa6B3B9PYANbm6O_tfU2amvk',
    dp:
      'f9dD0kUfrBzAS9DGhBQu1v3SA30PlfCE6Gl-oHwAd0kPijMRebvb7cBkzM4TQs3I0iAbZoY4Npgf9JdPHrCA-CAKoa' +
      'y-SpavqHO1DfDzpqHMwCCwBduMypI5c0By-4FRiQW8hyBYNCsaFAsC43MOPMCHmoI_NdmSWWcY9M_A72U',
    dq:
      'Eov7Svlqwfa6jdCv-z6HrX8PMku4I9Xden2rMVGqUE_1jlalAw3i66btJLowqqkzKOTBL4DvOVcyUy7GulnE5AM1_J' +
      'MiO557GIbGnwY_U7pi5w2OJQoJvaNScnJJdx36NA10O-U9Oq57QSznEpH1dWUSQPSIbbPs1Lz8kjSKYwk',
    qi:
      'MP4wMSLG8t1SRw1o8wXhVZdQUpF-GdQoX3LdKA4MZUU_AbJHom29qaC6pPAVPJb3Io9PsyEFjGg5ab7Y1IjTFuKgfc' +
      'eHbWm8heKW3cMq0WgaquUsriFatmMNQbzKFwt019wQZFO5Xq6Ixf1TZQ9WS4Iork4FfRGqCy0SyhApSQI',
  },
  p256: {
    kty: 'EC',
    x: 'BsOGwETlbYIyzWh362HOPTOSI4ezNtugmtNvC7-yKjk',
    y: '-5rvaM6Pk9TSF02_-ZvT8UGokt-PD3tyJ3wrOk13k8s',
    crv: 'P-256',
    d: 'CFFT0FGQF9eVowSOObY9SlhOdLMnFNlwOmj6ptLwB3Q',
  },
  p384: {
    kty: 'EC',
    x: 'Z6kWNljUZSMTZ7mxgJPg0ogGtpkbABABQgED9aZyu8PwAuwx1mksASE27uUZ02TB',
    y: 'bacMI1wXBfg0a-pN3feUEbYqkgtjhTwQFUC90qr2j54oNJ70yqi3O1hUmZrtAMvy',
    crv: 'P-384',
    d: 'dTLMQMmGPXiiNhJ5JN6E9Ereme4rfQXP7D5j2Ekw7PmGwUTQutKz47wPlV4F7hz7',
  },
  p521: {
    kty: 'EC',
    x: 'ATn3surmAy7RB0Ev_XqK6E7O75D15lXUPWVGITC_Z3NvK_lQ02Cj5Mfofv3mT6QGeGcoNzS4QjQVPeyrkfxp6sWM',
    y: 'AIxw0QCVfXeCt1XdyhxhgfDUNlyZWqyF5_LCEb2iXQg0qgXXojZzmVKwBN6QwHMXY_UOSgQKJQZQvRSqxXHOAQvC',
    crv: 'P-521',
    d: 'AMiKeUr8ElTzKHFluVGE8c5i1k0lluJqLM-For2LpWzXQf3ZaQa6dfcr1p4SRPaeGl2cDLG0WjQmTzs-RkJfpguJ',
  },
  ed25519: {
    crv: 'Ed25519',
    d: 'Kvqy1J3qIPLWgzf7fSYX54Cp8TWnI5pw-9lsrWPitAY',
    x: 'CMQFqe25HAdQIApkHC3mFsCfQm1p646dB0BKj6JZHuA',
    kty: 'OKP',
  },
  x25519: {
    crv: 'X25519',
    d: 'SMXJp6GC3xsAR20J6ZXIB7qbSK9209xXeqRZzb4o8UE',
    x: 'sLElO0lDQeHsBFR5xeQUcYbbU1h4taGxqMB8xpgq0EU',
    kty: 'OKP',
  },
};

// What Node made with the keys.
const MADE = {
  ecdsa:
    'eRXk9o/J9IMGpclD1dFdMNnGZwp/1Y/BlzAEH1vGRR7XJDPYXXPSx+w1h4Cah6EjRLSMEikcIGOG41DKEQgX1Q==',
  pss:
    'dAm5PdVy1UoQSUNknOTisK/WzhLCDtXaqU4AEPAM+ck/TLgCScTo/WamLoE5ks2eXVneTZHQPZyxsOWGPYWHi2Vnac' +
    'iu+j+X6k7cBALh1ySNlXAeVT64RUa3G+YhMNZSm2670cwwQiTWmHTcfj5UeTRYEroP+9mzRdzK9B8vx1XGMy5FvoPj' +
    'VUVBmgZice2xmWpIswXNueyRjNATstUF+CxfG5N/xMk9tm8UyhmsrxUc1LlE750PAjPVY3FYR9oxcN3QBIYmnHecjM' +
    'E/aoPKCLMY+lStmA9sdEa8JpESZ4ScknstvNuySrwe/YrrkjRkzMpxfBGRqFVv4gCUQGhNdg==',
  oaep:
    'PK92PyUNXJvow2/Me8O1GMWTevNSmsJveSbjzBcjrO9zOqbrvkYPIGA9B9vTIBMGbCG3hlNdc6Vlk7HQQQfIeZ2+2a' +
    'arSbNmXYOfPltHIjLebqWdNWJhqn0PIzDFtmbdkwlmjkTeRi1VrdKJY7+79pa2aYGvZZvoz1XKlk4ve0OXy21x89Ku' +
    'REbjcmktddNcy0sMLnOq5crpvixzvH9XVK8hPBpO/Mtmm+mtPyafg6itvlcDEaup9K0wd8MuwGNLqka4Zhy0iSx7dK' +
    'Nshfd7ibaXSCTAKcBgm7KD7talYs2hsXjbwMIdwbWSdwEWea7Bi8OKTLDKX2nbZQJ8ChfL7A==',
};

const { subtle } = crypto;
const hex = (data: ArrayBuffer) => Buffer.from(data).toString('hex');
const data = new TextEncoder().encode('some data');

type Key = JsonWebKey & { d?: string };
const publicOf = ({ d, p, q, dp, dq, qi, ...rest }: Key): JsonWebKey => rest;

async function attempt(name: string, act: () => Promise<unknown>) {
  try {
    console.log(name, await act());
  } catch (error) {
    const { name: kind, message, code } = error as DOMException;
    console.log(name, kind, message, code, error instanceof DOMException);
  }
}

const any = (value: unknown) => value as never;

const ALGORITHMS: [name: string, algorithm: object, key: keyof typeof JWK, used: KeyUsage[], using: KeyUsage[]][] = [
  ['RSASSA-PKCS1-v1_5', { hash: 'SHA-1' }, 'rsa', ['sign'], ['verify']],
  ['RSASSA-PKCS1-v1_5', { hash: 'SHA-256' }, 'rsa', ['sign'], ['verify']],
  ['RSA-PSS', { hash: { name: 'sha-384' } }, 'rsa', ['sign'], ['verify']],
  ['RSA-OAEP', { hash: 'SHA-1' }, 'rsa', ['decrypt', 'unwrapKey'], ['wrapKey', 'encrypt']],
  ['RSA-OAEP', { hash: 'SHA-512' }, 'rsa', ['decrypt'], ['encrypt']],
  ['ECDSA', { namedCurve: 'P-256' }, 'p256', ['sign'], ['verify']],
  ['ECDSA', { namedCurve: 'P-521' }, 'p521', ['sign'], ['verify']],
  ['ECDH', { namedCurve: 'P-384' }, 'p384', ['deriveBits', 'deriveKey'], []],
  ['Ed25519', {}, 'ed25519', ['sign'], ['verify']],
  ['X25519', {}, 'x25519', ['deriveKey'], []],
];

async function encodings() {
  for (const [name, options, key, used, using] of ALGORITHMS) {
    const algorithm = { name, ...options };
    const privateKey = await subtle.importKey('jwk', JWK[key], algorithm, true, used);
    const publicKey = await subtle.importKey('jwk', publicOf(JWK[key]), algorithm, true, using);
    console.log(privateKey, publicKey);
    console.log(await subtle.exportKey('jwk', privateKey), await subtle.exportKey('jwk', publicKey));
    const [pkcs8, spki] = [await subtle.exportKey('pkcs8', privateKey), await subtle.exportKey('spki', publicKey)];
    console.log(hex(pkcs8), hex(spki));
    const again = await subtle.importKey('pkcs8', pkcs8, algorithm, true, used);
    console.log(hex(await subtle.exportKey('pkcs8', again)) === hex(pkcs8), again.type, again.algorithm);
    console.log((await subtle.importKey('spki', spki, algorithm, true, using)).usages);
    await attempt('raw', async () => {
      const raw = await subtle.exportKey('raw', publicKey);
      const own = await subtle.importKey('raw', raw, algorithm, true, using);
      return [hex(raw), hex(await subtle.exportKey('spki', own)) === hex(spki)];
    });
    await attempt('raw', () => subtle.exportKey('raw', privateKey));
    await attempt('spki', () => subtle.exportKey('spki', privateKey));
    await attempt('pkcs8', () => subtle.exportKey('pkcs8', publicKey));
    await attempt('hidden', async () =>
      subtle.exportKey('pkcs8', await subtle.importKey('pkcs8', pkcs8, algorithm, false, used)),
    );
    await attempt('usages', () => subtle.importKey('pkcs8', pkcs8, algorithm, true, []));
    await attempt('usages', () => subtle.importKey('pkcs8', pkcs8, algorithm, true, ['wrapKey', 'verify']));
    await attempt('data', () => subtle.importKey('pkcs8', data, algorithm, true, used));
    await attempt('data', () => subtle.importKey('spki', data, algorithm, true, using));
    await attempt('data', () => subtle.importKey('raw', data, algorithm, true, using));
    const { kty, ...rest } = JWK[key] as Key;
    await attempt('kty', () => subtle.importKey('jwk', rest, algorithm, true, used));
    await attempt('kty', () => subtle.importKey('jwk', { ...rest, kty: 'oct' }, algorithm, true, used));
    await attempt('crv', () => subtle.importKey('jwk', { ...rest, kty, crv: 'other' }, algorithm, true, used));
    await attempt('use', () => subtle.importKey('jwk', { ...rest, kty, use: 'other' }, algorithm, true, used));
    await attempt('ext', () => subtle.importKey('jwk', { ...rest, kty, ext: false }, algorithm, true, used));
    await attempt('alg', () => subtle.importKey('jwk', { ...rest, kty, alg: 'ES384' }, algorithm, true, used));
    await attempt('key_ops', () => subtle.importKey('jwk', { ...rest, kty, key_ops: [] }, algorithm, true, used));
  }
  const spki = await subtle.exportKey('spki', await subtle.importKey('jwk', publicOf(JWK.p256), { name: 'ECDSA', namedCurve: 'P-256' }, true, []));
  await attempt('type', () => subtle.importKey('spki', spki, { name: 'RSA-PSS', hash: 'SHA-1' }, true, []));
  await attempt('type', () => subtle.importKey('spki', spki, 'Ed25519', true, []));
  await attempt('curve', () => subtle.importKey('spki', spki, { name: 'ECDSA', namedCurve: 'P-384' }, true, []));
  await attempt('curve', () => subtle.importKey('spki', spki, { name: 'ECDSA', namedCurve: 'P-1' }, true, []));
  await attempt('hash', () => subtle.importKey('spki', spki, 'RSA-PSS', true, []));
}

const importBoth = async (algorithm: object, key: keyof typeof JWK, used: KeyUsage[], using: KeyUsage[]) => ({
  privateKey: await subtle.importKey('jwk', JWK[key], any(algorithm), true, used),
  publicKey: await subtle.importKey('jwk', publicOf(JWK[key]), any(algorithm), true, using),
});

async function signatures() {
  for (const [importing, signing, key] of [
    [{ name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' }, 'RSASSA-PKCS1-v1_5', 'rsa'],
    [{ name: 'RSA-PSS', hash: 'SHA-512' }, { name: 'RSA-PSS', saltLength: 0 }, 'rsa'],
    [{ name: 'RSA-PSS', hash: 'SHA-256' }, { name: 'RSA-PSS', saltLength: 20 }, 'rsa'],
    [{ name: 'ECDSA', namedCurve: 'P-256' }, { name: 'ECDSA', hash: 'SHA-256' }, 'p256'],
    [{ name: 'ECDSA', namedCurve: 'P-384' }, { name: 'ECDSA', hash: 'SHA-512' }, 'p384'],
    [{ name: 'ECDSA', namedCurve: 'P-521' }, { name: 'ECDSA', hash: 'SHA-1' }, 'p521'],
    [{ name: 'Ed25519' }, 'Ed25519', 'ed25519'],
  ] as const) {
    const { privateKey, publicKey } = await importBoth(importing, key, ['sign'], ['verify']);
    const signature = await subtle.sign(signing, privateKey, data);
    const isRandom = importing.name === 'ECDSA' || (signing as { saltLength?: number }).saltLength === 20;
    console.log(importing, signature.byteLength, isRandom ? '' : hex(signature));
    console.log(await subtle.verify(signing, publicKey, signature, data));
    console.log(await subtle.verify(signing, publicKey, signature, new Uint8Array(3)));
    console.log(await subtle.verify(signing, publicKey, new Uint8Array(4), data));
    await attempt('sign', () => subtle.sign(signing, publicKey, data));
    await attempt('verify', () => subtle.verify(signing, privateKey, signature, data));
    await attempt('other', () => subtle.sign('HMAC', privateKey, data));
  }
  const ecdsa = await importBoth({ name: 'ECDSA', namedCurve: 'P-256' }, 'p256', ['sign'], ['verify']);
  const pss = await importBoth({ name: 'RSA-PSS', hash: 'SHA-256' }, 'rsa', ['sign'], ['verify']);
  const verify = (algorithm: object, key: CryptoKey, made: string) =>
    subtle.verify(any(algorithm), key, Buffer.from(made, 'base64'), data);
  console.log(await verify({ name: 'ECDSA', hash: 'SHA-256' }, ecdsa.publicKey, MADE.ecdsa));
  console.log(await verify({ name: 'ECDSA', hash: 'SHA-384' }, ecdsa.publicKey, MADE.ecdsa));
  console.log(await verify({ name: 'RSA-PSS', saltLength: 32 }, pss.publicKey, MADE.pss));
  console.log(await verify({ name: 'RSA-PSS', saltLength: 31 }, pss.publicKey, MADE.pss));
  await attempt('salt', () => subtle.sign({ name: 'RSA-PSS', saltLength: 900 }, pss.privateKey, data));
  await attempt('salt', () => subtle.sign('RSA-PSS', pss.privateKey, data));
  await attempt('hash', () => subtle.sign('ECDSA', ecdsa.privateKey, data));
}

async function encryption() {
  const { privateKey, publicKey } = await importBoth(
    { name: 'RSA-OAEP', hash: 'SHA-384' },
    'rsa',
    ['decrypt', 'unwrapKey'],
    ['encrypt', 'wrapKey'],
  );
  const text = (bytes: ArrayBuffer) => new TextDecoder().decode(bytes);
  const encrypted = await subtle.encrypt('RSA-OAEP', publicKey, data);
  console.log(encrypted.byteLength, text(await subtle.decrypt('RSA-OAEP', privateKey, encrypted)));
  const made = Buffer.from(MADE.oaep, 'base64');
  console.log(text(await subtle.decrypt({ name: 'RSA-OAEP', label: data }, privateKey, made)));
  await attempt('label', () => subtle.decrypt('RSA-OAEP', privateKey, made));
  await attempt('long', () => subtle.encrypt('RSA-OAEP', publicKey, new Uint8Array(200)));
  await attempt('usage', () => subtle.encrypt('RSA-OAEP', privateKey, data));
  const secret = await subtle.importKey('raw', new Uint8Array(16), 'AES-GCM', true, ['encrypt']);
  const wrapped = await subtle.wrapKey('raw', secret, publicKey, 'RSA-OAEP');
  const own = await subtle.unwrapKey('raw', wrapped, privateKey, 'RSA-OAEP', 'AES-GCM', true, ['encrypt']);
  console.log(own, hex(await subtle.exportKey('raw', own)));

  const wrapping = await subtle.importKey('raw', new Uint8Array(32), 'AES-GCM', false, ['wrapKey', 'unwrapKey']);
  const gcm = { name: 'AES-GCM', iv: new Uint8Array(12) };
  const signing = await subtle.importKey('jwk', JWK.p256, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
  const hidden = await subtle.wrapKey('pkcs8', signing, wrapping, gcm);
  console.log(hex(hidden));
  console.log(await subtle.unwrapKey('pkcs8', hidden, wrapping, gcm, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign']));
}

async function sharedSecrets() {
  for (const [algorithm, key] of [
    [{ name: 'ECDH', namedCurve: 'P-256' }, 'p256'],
    [{ name: 'ECDH', namedCurve: 'P-384' }, 'p384'],
    [{ name: 'ECDH', namedCurve: 'P-521' }, 'p521'],
    [{ name: 'X25519' }, 'x25519'],
  ] as const) {
    const { privateKey, publicKey } = await importBoth(algorithm, key, ['deriveBits', 'deriveKey'], []);
    const { name } = algorithm;
    const deriving = { name, public: publicKey };
    console.log(hex(await subtle.deriveBits(deriving, privateKey, null)));
    for (const length of [0, 8, 13, 128, 1024]) {
      await attempt(`${length}`, async () => hex(await subtle.deriveBits(deriving, privateKey, length)));
    }
    const secret = await subtle.deriveKey(deriving, privateKey, { name: 'AES-CBC', length: 256 }, true, ['encrypt']);
    console.log(secret, hex(await subtle.exportKey('raw', secret)));
    const pair = (await subtle.generateKey(algorithm, false, ['deriveBits'])) as CryptoKeyPair;
    const [mine, theirs] = [
      await subtle.deriveBits({ name, public: pair.publicKey }, privateKey, 256),
      await subtle.deriveBits(deriving, pair.privateKey, 256),
    ];
    console.log(hex(mine) === hex(theirs));
    await attempt('private', () => subtle.deriveBits({ name, public: privateKey }, privateKey, 8));
    await attempt('missing', () => subtle.deriveBits(name, privateKey, 8));
    await attempt('usage', () => subtle.deriveBits(deriving, publicKey, 8));
  }
  const small = await importBoth({ name: 'ECDH', namedCurve: 'P-256' }, 'p256', ['deriveBits'], []);
  const large = await importBoth({ name: 'ECDH', namedCurve: 'P-384' }, 'p384', ['deriveBits'], []);
  const other = await importBoth({ name: 'X25519' }, 'x25519', ['deriveBits'], []);
  await attempt('curve', () => subtle.deriveBits({ name: 'ECDH', public: large.publicKey }, small.privateKey, 8));
  await attempt('type', () => subtle.deriveBits({ name: 'ECDH', public: other.publicKey }, small.privateKey, 8));
}

async function newKeys() {
  const rsa = { modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' };
  for (const [algorithm, usages] of [
    [{ name: 'RSASSA-PKCS1-v1_5', ...rsa }, ['sign', 'verify']],
    [{ name: 'RSA-OAEP', ...rsa }, ['decrypt', 'encrypt']],
    [{ name: 'ECDSA', namedCurve: 'P-521' }, ['verify', 'sign']],
    [{ name: 'ECDH', namedCurve: 'P-256' }, ['deriveKey']],
    [{ name: 'Ed25519' }, ['sign', 'verify']],
    [{ name: 'X25519' }, ['deriveBits']],
  ] as [AlgorithmIdentifier, KeyUsage[]][]) {
    console.log(await subtle.generateKey(algorithm, false, usages));
    await attempt('empty', () => subtle.generateKey(algorithm, true, []));
    await attempt('usages', () => subtle.generateKey(algorithm, true, ['wrapKey', 'sign', 'deriveBits']));
  }
  await attempt('exponent', () =>
    subtle.generateKey({ name: 'RSA-PSS', ...rsa, publicExponent: new Uint8Array(5).fill(1) }, true, ['sign']),
  );
  await attempt('exponent', () =>
    subtle.generateKey({ name: 'RSA-PSS', ...rsa, publicExponent: new Uint8Array(1).fill(2) }, true, ['sign']),
  );
  await attempt('length', () =>
    subtle.generateKey(any({ name: 'RSA-PSS', hash: 'SHA-1', publicExponent: data }), true, ['sign']),
  );
  await attempt('curve', () => subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-1' }, true, ['sign']));

  const signing = await subtle.importKey('jwk', JWK.p256, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
  const own = KeyObject.from(signing);
  console.log(own.type, own.asymmetricKeyDetails, own.equals(createPrivateKey({ key: any(JWK.p256), format: 'jwk' })));
}

export async function main() {
  await encodings();
  await signatures();
  await encryption();
  await sharedSecrets();
  await newKeys();
}
