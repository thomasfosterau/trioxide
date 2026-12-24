// node:crypto with asymmetric keys: their encodings, signatures, RSA encryption and shared secrets.

import {
  ECDH,
  KeyObject,
  constants,
  createECDH,
  createPrivateKey,
  createPublicKey,
  createSecretKey,
  createSign,
  createVerify,
  diffieHellman,
  generateKeyPair,
  generateKeyPairSync,
  getCurves,
  privateDecrypt,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
  sign,
  verify,
} from 'node:crypto';
import type { JsonWebKey } from 'node:crypto';
import { promisify } from 'node:util';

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
  k256: {
    kty: 'EC',
    x: 'OsmzfL8vOUkQ7ESmgfNIcZ_6V5D1OAeCnUkcf7eNhfE',
    y: 'd1DXE88BsN6KDnZyx9zPKcFVa_17EwFQ4I_8VJPmyQk',
    crv: 'secp256k1',
    d: 'OoJFP-lziMmyrjbDNc8nGAlanI9PbVpcHw2GtrPhTeY',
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
const SIGNED: [string, string | null, object, string][] = [
  [
    'p256',
    'sha256',
    {},
    'MEYCIQD+yQT5kejdGKxmk+6ofVvEtKPNH2/gzYSCQFSmyGhFsQIhAKZNkzuVgLSZG+jA2jfLE5Hwcwjf6EVW+qCIig' +
    'iKBY6d',
  ],
  [
    'p384',
    'sha384',
    {},
    'MGQCMBF2mWOPz6keRHtv1LOmwFW1MdVHSTusq+UACMCmXIK0bCaTR5zATNyBnDAAfYzFiQIwfgSegi8sgPLScW3kTg' +
    'sTznsOW3iUGSVbIjcKbC/+cwHx3rn701B5/01B1tcX3YfF',
  ],
  [
    'p521',
    'sha512',
    {},
    'MIGGAkEOiswOY3tQkmNNtqFQlNv0E8v0uZLEzrl/wU0o2hkrgXshXSXNHhyYkssSwkGB5PBzyFUNsPRIlV676VSJNQ' +
    '/lFgJBQPI9Zmz0wnIH+opeV9Z1xwOD7mywbHuxfwQSUUQ5O0zOBbeEIYVh6dZJwnHjODLNB/WmWF0bh0bacl0NYbIi' +
    'jIE=',
  ],
  [
    'k256',
    'sha256',
    {},
    'MEQCIDF1LKBrST6S31JUv9zrT6U822Qdl7ef/7RW75c2wl+eAiAb9ptt2zLWima+l5hqX6xybFbfnef/jXSOXRNEAk' +
    'P0Bw==',
  ],
  [
    'p256',
    'sha512',
    { dsaEncoding: 'ieee-p1363' },
    'Z5ZuW64BHsrxbi50eXWiKE90x6+aums2eaUzl2jmrG1x+4vYe7Fh5cqrGzwG51P0jYE9VC8gAIAVoaxMkiamxQ==',
  ],
  [
    'p521',
    'sha1',
    { dsaEncoding: 'ieee-p1363' },
    'AcM/pxTJZD0SP2la6ExVmBbXWx5jJ9ge8II1p52KZP+vifcqvXL0Mh7NL+iE3Khn1sPSYEf3J5GE/UTXhPeSM03UAR' +
    '5VbB05nY5LSu16SqIN6t3pRAIWHeJqKlbkEpcujFOPFklBlruM8OEjUIOr+r6tnDCtGOeIyknN0Cd77U0+fP6M',
  ],
  [
    'rsa',
    'sha256',
    { padding: 6 },
    'fZlorlnRMtafJkyD944mvkD9fjmOu8DH/n6iwgXldhapk0v49yCqzMbSZy1/LfX6QoISkVdCcjvrACQJX+xRnMh4dv' +
    '1P320qBm0prbIAOFRZlnoZHI04cGWYYA4CtEorkRZn/58GwQdibj31nIJEgopQQ9z50JoEAuNwO5NQfKpEt7pCJleT' +
    '9DbIeTVMbj381OYp47PMscnMG/NZsQHwVqYNMqx4jRtEtR/3QxZXejMdZn5zvFTmgemsil2f//1UzJ4+Zwpgd2kkdx' +
    'uYcnCY+A0BhP6x8PAEf9Tf6w8jVYtwFR9O2wcp7T7Bels5HLSqxcMB3PV1AeEALjQuMIXP2Q==',
  ],
  [
    'rsa',
    'sha512',
    { padding: 6, saltLength: 20 },
    'dPqbIRYWUKDTgo36TQwGmet8qxCMNhVuCxGn6EKuG863hkGCPsw0u2yZP3QficwAPdXOxBWp5GcJi5SeyrKrnsqYMr' +
    'Fs5K7j0wn0bMRGBWZD9VPGN85nwFhUBoz5kC/pEa+GhZazXgnxDeO5RwMcvVoua9DFL5SbDvc9Wdg1tIUlQi6dSnVx' +
    '8jeDLetVtHmpMXSl03zrBFFyviAPwjTFuQrB6g+cn45mp7U0awp0KdRe85rQBJx+H5YjVgGbvQgcS3AD8Lgr/8F3jR' +
    '9w6tp3RFAq7bQ9YiQMQl98KJhMTrxVgoJdup3myn3eS62lzDSj0YoBQdRczGXGRd/2FQWiqg==',
  ],
];
const SEALED =
  'K5mji4U0Oq9+PTULJTGM6kCMiEqoEr0Uc6JaJv7Ya7pjy/VJJIbArpsNIrBmbKrr05Dqv6cO4VSx2VuckwDwBJ6LfM' +
  'BWcKt1exqf0ifh5IECDSHh8BHrWwQrSK1SXWvYvJCXSKs6rd54/4D2+MpYvjuXkhG/8nHzYrpHQzG8GnX3m9soeBUV' +
  'V5bUu0KuEXDZO+2bMhNdTTizg0FRE2GdR7FGvRwHCE7c0KzCmCgul2TjNEKoGh++GEKtNFwD1+6N5EGskkJOmy1g5L' +
  'MOqyKMGxRakLOXUTumQDSW4vzzZOagGQtZlGTB6LREB2cFRURr/+NJW2Gh9nJsxhlEzmOyMQ==';
const ENCRYPTED = `-----BEGIN ENCRYPTED PRIVATE KEY-----
MIGjMF8GCSqGSIb3DQEFDTBSMDEGCSqGSIb3DQEFDDAkBBCFXdwjYakaYxrXjHKM
Gv3OAgIIADAMBggqhkiG9w0CCQUAMB0GCWCGSAFlAwQBKgQQGSaE6RPkV9tw4E1o
TyHBBQRAj7wLc7bwhdTzUBgGesr0wcVgvKnnj+02024hDqbEARjUGrAbjK0Ois2r
6TYV+B4/+jPAYxiJIHJGP4L2qsMlHA==
-----END ENCRYPTED PRIVATE KEY-----
`;

const names = Object.keys(JWK) as (keyof typeof JWK)[];
const privateKeys = Object.fromEntries(
  names.map((name) => [name, createPrivateKey({ key: JWK[name] as JsonWebKey, format: 'jwk' })]),
) as Record<keyof typeof JWK, KeyObject>;
const publicKeys = Object.fromEntries(
  names.map((name) => [name, createPublicKey(privateKeys[name])]),
) as Record<keyof typeof JWK, KeyObject>;
const data = Buffer.from('some data');

function attempt(name: string, act: () => unknown) {
  try {
    console.log(name, act());
  } catch (error) {
    // OpenSSL's own stack of errors isn't there.
    const { name: kind, message, opensslErrorStack: _, ...rest } = error as Error & { opensslErrorStack: unknown };
    console.log(name, kind, message, (error as { code?: string }).code, rest);
  }
}

const any = (value: unknown) => value as never;

function encodings() {
  for (const name of names) {
    const [privateKey, publicKey] = [privateKeys[name], publicKeys[name]];
    console.log(name, privateKey.type, publicKey.type, privateKey.asymmetricKeyType, publicKey.asymmetricKeyDetails);
    console.log(privateKey.export({ format: 'jwk' }), publicKey.export({ format: 'jwk' }));
    const privateTypes = ['pkcs8', ...(name === 'rsa' ? ['pkcs1'] : name.endsWith('6') || /^p/.test(name) ? ['sec1'] : [])];
    for (const type of privateTypes) {
      const pem = privateKey.export({ type: any(type), format: 'pem' }) as string;
      const der = privateKey.export({ type: any(type), format: 'der' }) as Buffer;
      console.log(type, pem, der.toString('base64'));
      console.log(createPrivateKey(pem).equals(privateKey), createPublicKey(pem).equals(publicKey));
      console.log(createPrivateKey({ key: der, format: 'der', type: any(type) }).equals(privateKey));
    }
    for (const type of name === 'rsa' ? ['spki', 'pkcs1'] : ['spki']) {
      const pem = publicKey.export({ type: any(type), format: 'pem' }) as string;
      const der = publicKey.export({ type: any(type), format: 'der' }) as Buffer;
      console.log(type, pem, der.toString('base64'));
      console.log(createPublicKey(Buffer.from(pem)).equals(publicKey), publicKey.equals(privateKey));
      console.log(createPublicKey({ key: der, format: 'der', type: any(type) }).equals(publicKey));
    }
    for (const cipher of ['aes-128-cbc', 'aes-256-cbc']) {
      const pem = privateKey.export({ type: 'pkcs8', format: 'pem', cipher, passphrase: 'secret' }) as string;
      console.log(pem.split('\n')[0], createPrivateKey({ key: pem, passphrase: 'secret' }).equals(privateKey));
    }
  }
  console.log(createPrivateKey({ key: ENCRYPTED, passphrase: 'secret' }).equals(privateKeys.ed25519));
  attempt('no passphrase', () => createPrivateKey(ENCRYPTED));
  attempt('wrong passphrase', () => createPrivateKey({ key: ENCRYPTED, passphrase: 'other' }));
}

function invalidKeys() {
  const { rsa, p256, ed25519 } = publicKeys;
  attempt('pem', () => createPrivateKey('nonsense'));
  attempt('pem', () => createPublicKey('nonsense'));
  attempt('pem', () => createPrivateKey('-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n'));
  attempt('pem', () => createPrivateKey(rsa.export({ type: 'spki', format: 'pem' })));
  for (const type of ['pkcs8', 'pkcs1', 'sec1']) {
    attempt(type, () => createPrivateKey({ key: Buffer.from('aa'), format: 'der', type: any(type) }));
  }
  attempt('spki', () => createPublicKey({ key: Buffer.from('aa'), format: 'der', type: 'spki' }));
  attempt('type', () => createPublicKey({ key: Buffer.from('aa'), format: 'der' }));
  attempt('format', () => createPublicKey({ key: 'a', format: any('other') }));
  attempt('public', () => createPublicKey(any(rsa)));
  attempt('private', () => createPrivateKey(any(privateKeys.rsa)));
  attempt('number', () => createPrivateKey(any(1)));
  attempt('empty', () => createPublicKey(any({})));
  attempt('jwk', () => createPublicKey({ key: { kty: 'EC', crv: 'P-256', x: 'AA', y: 'AA' }, format: 'jwk' }));
  attempt('jwk', () => createPublicKey({ key: { kty: 'oct' }, format: 'jwk' }));
  attempt('jwk', () => createPublicKey({ key: { kty: 'EC', crv: 'P-1' }, format: 'jwk' }));
  attempt('jwk', () => createPublicKey({ key: { kty: 'RSA', n: 'AQAB' }, format: 'jwk' }));
  attempt('jwk', () => createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: 'AQAB' }, format: 'jwk' }));
  attempt('export', () => rsa.export(any(undefined)));
  attempt('export', () => rsa.export({ type: any('pkcs8'), format: 'pem' }));
  attempt('export', () => p256.export({ type: 'pkcs1', format: 'pem' }));
  attempt('export', () => ed25519.export(any({ type: 'spki' })));
  attempt('export', () => privateKeys.p256.export({ type: 'pkcs1', format: 'pem' }));
  attempt('export', () => privateKeys.rsa.export({ type: 'pkcs8', format: 'pem', passphrase: 'a' }));
  attempt('export', () => privateKeys.rsa.export({ type: 'pkcs8', format: 'pem', cipher: 'aes-256-cbc' }));
  attempt('export', () => privateKeys.rsa.export({ type: 'pkcs8', format: 'pem', cipher: 'no', passphrase: 'a' }));
  attempt('export', () => privateKeys.rsa.export({ type: 'pkcs1', format: 'der', cipher: 'a', passphrase: 'a' }));
}

function signatures() {
  const { rsa, ed25519 } = privateKeys;
  for (const hash of ['sha1', 'sha224', 'sha256', 'RSA-SHA384', 'sha512', 'sha3-256', 'md5', 'ripemd160']) {
    const signature = createSign(hash).update('some ').update(Buffer.from('data')).sign(rsa, 'base64');
    console.log(hash, signature, createVerify(hash).update(data).verify(publicKeys.rsa, signature, 'base64'));
  }
  console.log(sign(null, data, ed25519), sign(undefined, data, rsa).toString('hex'));
  console.log(sign('sha256', data, { key: rsa, padding: constants.RSA_PKCS1_PSS_PADDING, saltLength: 0 }));
  for (const name of names.filter((name) => name !== 'x25519')) {
    const hashes = name === 'ed25519' ? [null] : ['sha1', 'sha256', 'sha512'];
    for (const hash of hashes) {
      const signature = sign(hash, data, privateKeys[name]);
      const changed = Buffer.from(signature);
      changed[changed.length - 1] ^= 1;
      const check = (bytes: Buffer, text = data) => verify(hash, text, publicKeys[name], bytes);
      console.log(name, hash, check(signature), check(changed), check(signature, Buffer.from('other')));
      if (name === 'rsa' || name === 'ed25519') continue;
      const raw = sign(hash, data, { key: privateKeys[name], dsaEncoding: 'ieee-p1363' });
      console.log(raw.length, verify(hash, data, { key: privateKeys[name], dsaEncoding: 'ieee-p1363' }, raw), check(raw));
    }
  }
  const { RSA_PKCS1_PSS_PADDING: padding, RSA_PSS_SALTLEN_AUTO, RSA_PSS_SALTLEN_DIGEST } = constants;
  for (const saltLength of [undefined, 10, RSA_PSS_SALTLEN_DIGEST]) {
    const signature = createSign('sha256').update(data).sign({ key: rsa, padding, saltLength });
    const check = (length?: number) => verify('sha256', data, { key: rsa, padding, saltLength: length }, signature);
    console.log(saltLength, check(saltLength), check(), check(RSA_PSS_SALTLEN_AUTO), check(11));
  }
  for (const [name, hash, options, signature] of SIGNED) {
    const key = { key: publicKeys[name as 'rsa'], ...options };
    console.log(name, verify(hash, data, any(key), Buffer.from(signature, 'base64')));
    console.log(name, verify(hash, Buffer.from('other'), any(key), Buffer.from(signature, 'base64')));
  }
}

function invalidSignatures() {
  const { rsa, p256, ed25519, x25519 } = privateKeys;
  attempt('sign', () => createSign('nope'));
  attempt('sign', () => createSign(any(1)));
  attempt('sign', () => sign('nope', data, rsa));
  attempt('sign', () => sign('sha256', data, ed25519));
  attempt('sign', () => createSign('sha256').update('a').sign(ed25519));
  attempt('sign', () => sign(null, data, x25519));
  attempt('sign', () => sign('sha256', data, publicKeys.rsa));
  attempt('sign', () => sign('sha256', data, any(undefined)));
  attempt('sign', () => sign('sha256', any('text'), rsa));
  attempt('sign', () => sign('sha256', data, { key: rsa, padding: 6, saltLength: 900 }));
  attempt('sign', () => sign('sha256', data, { key: rsa, padding: 4 }));
  attempt('sign', () => sign('sha256', data, { key: p256, dsaEncoding: any('other') }));
  attempt('sign', () => {
    const signer = createSign('sha256').update('a');
    signer.sign(rsa);
    signer.update('b');
  });
  for (const name of ['rsa', 'p256', 'ed25519'] as const) {
    attempt(name, () => verify(name === 'ed25519' ? null : 'sha256', data, publicKeys[name], Buffer.from('zz')));
  }
  attempt('verify', () => verify('sha256', data, createSecretKey(data), data));
  attempt('verify', () => verify('sha256', data, rsa, any('text')));
}

function encryption() {
  const { rsa } = privateKeys;
  const text = Buffer.from('short');
  for (const options of [
    {},
    { padding: constants.RSA_PKCS1_PADDING },
    { oaepHash: 'sha256' },
    { oaepHash: 'sha512', oaepLabel: Buffer.from('label') },
  ]) {
    const encrypted = publicEncrypt({ key: publicKeys.rsa, ...options }, text);
    console.log(options, encrypted.length, privateDecrypt({ key: rsa, ...options }, encrypted).toString());
  }
  const block = Buffer.alloc(256, 7);
  const plain = publicEncrypt({ key: rsa, padding: constants.RSA_NO_PADDING }, block);
  console.log(plain.toString('hex'), privateDecrypt({ key: rsa, padding: constants.RSA_NO_PADDING }, plain).equals(block));
  const recoverable = privateEncrypt(rsa, text);
  console.log(recoverable, publicDecrypt(publicKeys.rsa, recoverable).toString());
  console.log(privateDecrypt({ key: rsa, oaepHash: 'sha256' }, Buffer.from(SEALED, 'base64')).toString());
  attempt('long', () => publicEncrypt(publicKeys.rsa, Buffer.alloc(300)));
  attempt('long', () => publicEncrypt({ key: rsa, padding: 1 }, Buffer.alloc(300)));
  attempt('long', () => privateEncrypt(rsa, Buffer.alloc(300)));
  attempt('none', () => publicEncrypt({ key: rsa, padding: 3 }, Buffer.alloc(30)));
  attempt('none', () => publicEncrypt({ key: rsa, padding: 3 }, Buffer.alloc(256, 255)));
  attempt('padding', () => publicEncrypt({ key: rsa, padding: 9 }, text));
  attempt('ec', () => publicEncrypt(publicKeys.p256, text));
  attempt('hash', () => publicEncrypt({ key: rsa, oaepHash: 'nope' }, text));
  attempt('decrypt', () => privateDecrypt(rsa, block));
  attempt('decrypt', () => privateDecrypt(publicKeys.rsa, block));
  // Not an error, which would tell something about the key, but bytes made up from the input.
  attempt('decrypt', () => privateDecrypt({ key: rsa, padding: constants.RSA_PKCS1_PADDING }, block));
  attempt('recover', () => publicDecrypt(rsa, block));
}

function sharedSecrets() {
  for (const [name, namedCurve] of [['p256', 'P-256'], ['p384', 'P-384'], ['p521', 'P-521'], ['k256', 'secp256k1']] as const) {
    const other = generateKeyPairSync('ec', { namedCurve });
    const secret = diffieHellman({ privateKey: privateKeys[name], publicKey: other.publicKey });
    console.log(secret.length, secret.equals(diffieHellman({ privateKey: other.privateKey, publicKey: publicKeys[name] })));
    console.log(diffieHellman({ privateKey: privateKeys[name], publicKey: publicKeys[name] }));
  }
  const { p256, x25519 } = privateKeys;
  console.log(diffieHellman({ privateKey: x25519, publicKey: publicKeys.x25519 }));
  attempt('types', () => diffieHellman({ privateKey: p256, publicKey: publicKeys.x25519 }));
  attempt('curves', () => diffieHellman({ privateKey: p256, publicKey: publicKeys.p384 }));
  attempt('public', () => diffieHellman({ privateKey: publicKeys.p256, publicKey: publicKeys.p256 }));
  attempt('missing', () => diffieHellman(any({ privateKey: p256 })));
  const zero = createPublicKey({ key: { kty: 'OKP', crv: 'X25519', x: Buffer.alloc(32).toString('base64url') }, format: 'jwk' });
  attempt('zero', () => diffieHellman({ privateKey: x25519, publicKey: zero }));

  for (const [curve, jwk] of [['prime256v1', JWK.p256], ['secp384r1', JWK.p384], ['secp521r1', JWK.p521], ['secp256k1', JWK.k256]] as const) {
    const [alice, bob] = [createECDH(curve), createECDH(curve)];
    alice.setPrivateKey(jwk.d, 'base64url');
    console.log(curve, alice.getPrivateKey('hex'), alice.getPublicKey('hex'));
    console.log(alice.getPublicKey('hex', 'compressed'), alice.getPublicKey(null, 'hybrid'));
    const point = bob.generateKeys('base64', 'compressed');
    console.log(alice.computeSecret(point, 'base64').equals(bob.computeSecret(alice.getPublicKey())));
    console.log(ECDH.convertKey(alice.getPublicKey(null, 'compressed'), curve, undefined, 'hex', 'uncompressed'));
  }
  const ecdh = createECDH('prime256v1');
  attempt('ecdh', () => createECDH('nope'));
  attempt('ecdh', () => ecdh.getPublicKey());
  attempt('ecdh', () => ecdh.getPrivateKey());
  attempt('ecdh', () => ecdh.computeSecret(Buffer.from('aa')));
  ecdh.generateKeys();
  attempt('ecdh', () => ecdh.computeSecret(Buffer.from('aa')));
  attempt('ecdh', () => ecdh.setPrivateKey(Buffer.alloc(32)));
  attempt('ecdh', () => ECDH.convertKey(Buffer.alloc(3), 'prime256v1'));
  attempt('ecdh', () => ecdh.getPublicKey('hex', any('other')));
  console.log(ecdh instanceof ECDH, ['prime256v1', 'secp384r1'].every((name) => getCurves().includes(name)));
}

async function newKeys() {
  const generate = promisify(generateKeyPair);
  const { privateKey, publicKey } = await generate('rsa', { modulusLength: 2048 });
  console.log(privateKey.type, publicKey.asymmetricKeyDetails, createPublicKey(privateKey).equals(publicKey));
  console.log(verify('sha256', data, publicKey, sign('sha256', data, privateKey)));
  const pair = await generate('ec', { namedCurve: 'secp384r1' });
  console.log(Object.keys(pair), pair.publicKey.asymmetricKeyDetails);
  const encoded = generateKeyPairSync('ed25519', {
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'der', cipher: 'aes-256-cbc', passphrase: 'secret' },
  });
  const key = createPrivateKey({ key: encoded.privateKey, format: 'der', type: 'pkcs8', passphrase: 'secret' });
  console.log(encoded.publicKey.length, createPublicKey(encoded.publicKey).equals(createPublicKey(key)));
  attempt('type', () => generateKeyPairSync(any('other'), {}));
  attempt('options', () => generateKeyPairSync('rsa', any(undefined)));
  attempt('curve', () => generateKeyPairSync('ec', { namedCurve: 'nope' }));
  attempt('length', () => generateKeyPairSync('rsa', { modulusLength: any('a') }));
  attempt('callback', () => generateKeyPair('ed25519', any({}), any(undefined)));
  await new Promise<void>((resolve) => {
    sign('sha256', data, privateKeys.rsa, (error, signature) => {
      console.log(error, signature);
      verify('sha256', data, publicKeys.rsa, signature, (error, isValid) => {
        console.log(error, isValid);
        resolve();
      });
    });
  });
}

export async function main() {
  encodings();
  invalidKeys();
  signatures();
  invalidSignatures();
  encryption();
  sharedSecrets();
  await newKeys();
}
