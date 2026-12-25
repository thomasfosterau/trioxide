// The rarer key types of node:crypto: DSA, RSA only for PSS, Diffie-Hellman, Ed448 and X448.

import {
  createPrivateKey,
  createPublicKey,
  createSign,
  createVerify,
  diffieHellman,
  generateKeyPair,
  generateKeyPairSync,
  getDiffieHellman,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
  sign,
  subtle,
  verify,
} from 'node:crypto';
import type { KeyObject } from 'node:crypto';
import { promisify } from 'node:util';

// Keys and signatures that Node made, only for these tests.
const KEYS = {
  dsa: `-----BEGIN PRIVATE KEY-----
MIIBSgIBADCCASsGByqGSM44BAEwggEeAoGBALmHF3NhjifO87N+DpCIJpvnh7LO
YxPe1iTEoNQOmN75VJKDpRIvO1+pNqWze/YPFnA0efecgYYq16SQMJl0wXlhlEQl
L9qaOJpBa3rAkoVXadNCRea5+VjiHSEKl+ePgeE30ylhYQJoB3kGl2aZ6r1SVXcX
Gzf0bT3rbbWGgpJvAhUAqRP5jYXpGuZfZKONRUorNilzLdkCgYAB0ucFa36QjKrz
jmJQu8AYxaAHv8ei2t5ZVmcBZ/KMCshwtfORxbtXby86gKC18OMi8DJLFsL5r0Y0
jNNr8Wif11KuKVUSRFmjZ88v0ydgqadl97kCQdWHSpsw5CfGLBydLvn8QTvvT1Br
TDKNYgxzzZJVMnDeezX3TAfWFOuxUQQWAhREVabOzLFJ6u9jq1rH6dU7ED1s/g==
-----END PRIVATE KEY-----
`,
  pss: `-----BEGIN PRIVATE KEY-----
MIICjgIBADAjBgkqhkiG9w0BAQowFqAPMA0GCWCGSAFlAwQCAQUAogMCARAEggJi
MIICXgIBAAKBgQGP/428S0ZeiWcDTogdK6jObqPtYrnogeSxRbcOgWEqY9wIuZj/
poS9qACEK7howwmjBGFv7NLSu9Mj76veOQQt6gGXE00dm0u41mutVcscFdz4R6Mq
5qyHEuiqHWg7EB73RyYXNZjNO1Wp+7kHIH3YlWTxtY1q2UJUiZqzRSeqpQIDAQAB
AoGABPAJpt5jAv29OMw6X+nPDqVM/rwuQVGBKjMLHHG6alSLPcxUuCstDk5Jm1gS
0bA+qTV/omsQ+yr4Y0QtIfQgOgxf8o41NTgTlA069OafOYb53lndWAZ1TDhSKNO1
Db/1KLisOOu8k/BgyFBVAVEc4IwnqIq6xw5AqOea8o3cdw0CQQHWbIliV/wIqq3g
D2vfEpe/Tk3kXy/Oe0/NZ5DA+j7OTqdfO+HMdRhQUpYH59Q1vR3x7rn543CIBcCS
R6qxKtVTAkEA2azO/Kld7D7n5echovuOFY/T7QN2QJgpJwGG5DhcxIhD7zX3ZsQ+
lVhMPhRlMZLz525nE4iAy3j34JZigfHJJwJBAIfdcRBmOPSH1xAPZChZRlqKUxTS
KQyJsNKyRqx1mg4byVtIAD780rjgIVTHMBMVO8DUIgJ6HdYrUyLsb/AbXuECQQCC
j6lTWQ8R3aVge2LsjC/r9OnrdrEeC2ZblAnhp4DVDNqah2cOR9U15NFORxNvSbJr
9Qd0auK9qKAdIHaTdH/vAkEBrDHjEb2xUrxCIi/viteGO9LkJXlM4G5nlSB3UJz/
rPBRa2VzdYMFxFj4RXoKnC0fpATGGr73IQ9uXpIuwp6IjQ==
-----END PRIVATE KEY-----
`,
  dh: `-----BEGIN PRIVATE KEY-----
MIGcAgEAMFMGCSqGSIb3DQEDATBGAkEAtgW+icyLsz807RYO4UHQfhRbwI7e6wUC
FjyOwJOM+O1ANaEM8bfIUct3pIu8YlmnyvCnHyAy2yGdZmZIIGwIhwIBAgRCAkAp
B93q44Ef3dMaOUTwt0iv8OfDk/EAAgtFsP+CjU/E4MreoeqnUVGks2EnRabTBqX8
I6UjZp7DZTZ+AsRZI68T
-----END PRIVATE KEY-----
`,
  ed448: `-----BEGIN PRIVATE KEY-----
MEcCAQAwBQYDK2VxBDsEOTl4n9dQZbLDnp2MJ4xe9Yq5SHY64uAQG127JCU7dHHX
h9e06Zusw5gh0ThVD4GLgnnpCd9TExyCww==
-----END PRIVATE KEY-----
`,
  x448: `-----BEGIN PRIVATE KEY-----
MEYCAQAwBQYDK2VvBDoEODR3IH62/ObYjS41HZge22q1ob0xJaY8mOwux3pv5R3p
WlS+NSutWUrD+0l6+7XdjjmeZBGhQIbY
-----END PRIVATE KEY-----
`,
  other: `-----BEGIN PUBLIC KEY-----
MEIwBQYDK2VvAzkAdBGM6Ye9TwEAPjN96+/ghAcHb5HWdao25YgXeEkXyZr7TmmM
2bcW1TrtsFfMgnW3fl8qGesecnI=
-----END PUBLIC KEY-----
`,
};
const ENCRYPTED = `-----BEGIN EC PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: AES-256-CBC,FC43BF9FD70176821BE83AC492CC57E3

vQH4P/bDarBOHqrngOBdE1XqFrinUgsfw9bGeb6HIg0rFRJYwLa4YEor25GQ1nTr
mw/FmNA7T+sJOWIxZRXGyBLyvt3l7f3+EGO2N4JU36LKYex5gNFeAQTd94q1n/CQ
fNNJojtWUERAWXbtEJ6I03h5fNfeLXc/cOlHbqs8iTk=
-----END EC PRIVATE KEY-----
`;
const SIGNATURES = {
  dsa:
    'MCwCFGJK5M47953ibYgpMD+FYWn4fSOsAhRcSMwvyQC+bH1DuVmChRbnoTxJ6A==',
  pss:
    'AK/uG69th1h7CSw3DkwMmdTlNAczNYBNYFzuyt1ZCvZX8x+51RFuxrT2/O+f9olJKXfUhK9FuLgSNiIvCtXtitvioatzIahc' +
    'IK6TQeYBhQ3OnEQP+htDiPDm6bT8FFi4LU0gztvPomnhX8WTAAuULLZrHkpVvlghsHNwhNAE8r9O',
};


const DATA = Buffer.from('some data');

function attempt(name: string, action: () => unknown): void {
  try {
    console.log(name, action());
  } catch (error) {
    const { name: kind, code, message } = error as NodeJS.ErrnoException;
    console.log(name, kind, code, message);
  }
}

function keys(): void {
  for (const [name, pem] of Object.entries(KEYS)) {
    if (name === 'other') continue;
    const key = createPrivateKey(pem);
    const open = createPublicKey(key);
    console.log(name, key.asymmetricKeyType, key.asymmetricKeyDetails);
    console.log(key.export({ type: 'pkcs8', format: 'pem' }) === pem, open.export({ type: 'spki', format: 'pem' }));
    const again = createPublicKey({ key: open.export({ type: 'spki', format: 'der' }), type: 'spki', format: 'der' });
    console.log(again.equals(open), open.asymmetricKeyDetails);
    attempt('jwk', () => key.export({ format: 'jwk' }));
    attempt('jwk', () => open.export({ format: 'jwk' }));
    attempt('pkcs1', () => key.export({ type: 'pkcs1', format: 'pem' }));
    attempt('encrypt', () => publicEncrypt(open, DATA));
    attempt('private encrypt', () => privateEncrypt(key, DATA));
    attempt('recover', () => publicDecrypt(open, DATA));
    const encrypted = key.export({ type: 'pkcs8', format: 'pem', cipher: 'aes-256-cbc', passphrase: 'word' });
    console.log(createPrivateKey({ key: encrypted, passphrase: 'word' }).equals(key));
  }
  const jwk = createPrivateKey(KEYS.ed448).export({ format: 'jwk' });
  console.log(createPrivateKey({ key: jwk, format: 'jwk' }).equals(createPrivateKey(KEYS.ed448)));
  attempt('short', () => createPublicKey({ key: { kty: 'OKP', crv: 'X448', x: 'AAAA' }, format: 'jwk' }));
}

/** PEM that is encrypted itself, as the older encodings of a key are. */
function encryptedPem(): void {
  const { privateKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
  for (const cipher of ['aes-128-cbc', 'aes-192-cbc', 'aes-256-cbc']) {
    const pem = privateKey.export({ type: 'sec1', format: 'pem', cipher, passphrase: 'word' }) as string;
    console.log(pem.split('\n').slice(0, 3).join().split(',').slice(0, 4), pem.split('\n').length);
    console.log(createPrivateKey({ key: pem, passphrase: 'word' }).equals(privateKey));
  }
  console.log(createPrivateKey({ key: ENCRYPTED, passphrase: 'word' }).asymmetricKeyType);
  attempt('no passphrase', () => createPrivateKey(ENCRYPTED));
  attempt('other passphrase', () => createPrivateKey({ key: ENCRYPTED, passphrase: 'other' }));
  attempt('cipher', () => createPrivateKey({ key: ENCRYPTED.replace('AES', 'NONE'), passphrase: 'word' }));
  attempt('vector', () => createPrivateKey({ key: ENCRYPTED.replace('CBC,', 'CBC,X'), passphrase: 'word' }));
}

/** What signs with a key and checks that gives, and what Node's signature does. */
function signatures(): void {
  for (const name of ['dsa', 'pss', 'ed448', 'x448', 'dh'] as const) {
    const key = createPrivateKey(KEYS[name]);
    const open = createPublicKey(key);
    for (const hash of ['sha256', 'sha1', 'md5', 'sha512', 'sha3-256', null]) {
      attempt(`${name} ${hash}`, () => {
        const signature = sign(hash, DATA, key);
        return [verify(hash, DATA, open, signature), verify(hash, Buffer.from('others'), open, signature)];
      });
    }
    attempt(`${name} Sign`, () => {
      const signature = createSign('sha256').update(DATA).sign(key);
      return createVerify('sha256').update(DATA).verify(open, signature);
    });
    attempt(`${name} Verify`, () => createVerify('md5').update(DATA).verify(open, DATA));
  }
  console.log(verify('sha512', DATA, KEYS.dsa, Buffer.from(SIGNATURES.dsa, 'base64')));
  console.log(verify('sha256', DATA, KEYS.pss, Buffer.from(SIGNATURES.pss, 'base64')));
  console.log(sign(null, DATA, KEYS.ed448).toString('base64'));
  const pair = sign('sha256', DATA, { key: KEYS.dsa, dsaEncoding: 'ieee-p1363' });
  console.log(pair.length, verify('sha256', DATA, { key: KEYS.dsa, dsaEncoding: 'ieee-p1363' }, pair));
  console.log(verify('sha256', DATA, KEYS.dsa, pair), verify('sha256', DATA, KEYS.dsa, Buffer.alloc(3)));
}

/** Every length of salt that a signature can be made with, and checked with. */
function salts(): void {
  const plain = generateKeyPairSync('rsa', { modulusLength: 1024 });
  const free = generateKeyPairSync('rsa-pss', { modulusLength: 1024 });
  const limited = { privateKey: createPrivateKey(KEYS.pss), publicKey: createPublicKey(KEYS.pss) };
  const lengths = [undefined, -5, -4, -3, -2, -1, 0, 16, 32, 200];
  for (const [name, { privateKey, publicKey }] of Object.entries({ plain, free, limited })) {
    for (const saltLength of lengths) {
      attempt(`${name} ${saltLength}`, () => {
        const signature = sign('sha256', DATA, { key: privateKey, padding: 6, saltLength });
        return lengths.slice(0, 9).map((length) => {
          try {
            return verify('sha256', DATA, { key: publicKey, padding: 6, saltLength: length }, signature);
          } catch (error) {
            return (error as Error).message.slice(26);
          }
        }).join();
      });
    }
    attempt(`${name} padding`, () => sign('sha256', DATA, { key: privateKey, padding: 1 }).length);
    attempt(`${name} no padding`, () => sign('sha256', DATA, { key: privateKey, padding: 3 }).length);
  }
}

/** How long the encodings of a new pair of keys are, but for a leading zero. */
function about({ publicKey, privateKey }: { publicKey: KeyObject; privateKey: KeyObject }): unknown[] {
  const isPair = publicKey.equals(createPublicKey(privateKey));
  return [publicKey.asymmetricKeyType, publicKey.asymmetricKeyDetails, privateKey.asymmetricKeyDetails, isPair];
}

function newKeys(): void {
  // Any options, as a program without types would have them.
  const generate = generateKeyPairSync as (
    type: string,
    options?: unknown,
  ) => { publicKey: KeyObject; privateKey: KeyObject };
  const prime = getDiffieHellman('modp5').getPrime();
  const cases: [string, unknown?][] = [
    ['dsa'],
    ['dsa', {}],
    ['dsa', { modulusLength: 1024 }],
    ['dsa', { modulusLength: 1000, divisorLength: 0 }],
    ['dsa', { modulusLength: 1024, divisorLength: 256 }],
    ['dsa', { modulusLength: 1024, divisorLength: 200 }],
    ['dsa', { modulusLength: 1024, divisorLength: -1 }],
    ['dsa', { modulusLength: 512 }],
    ['dsa', { modulusLength: 100 }],
    ['ed448'],
    ['x448', {}],
    ['rsa-pss'],
    ['rsa-pss', { modulusLength: 1024 }],
    ['rsa-pss', { modulusLength: 1024, hashAlgorithm: 'sha256' }],
    ['rsa-pss', { modulusLength: 1024, hashAlgorithm: 'RSA-SHA512', mgf1HashAlgorithm: 'sha1', saltLength: 3 }],
    ['rsa-pss', { modulusLength: 1024, mgf1HashAlgorithm: 'sha512-256' }],
    ['rsa-pss', { modulusLength: 1024, saltLength: 20 }],
    ['rsa-pss', { modulusLength: 1024, hash: 'sha256', mgf1Hash: 'sha384' }],
    ['rsa-pss', { modulusLength: 1024, hash: 'sha256', hashAlgorithm: 'sha1' }],
    ['rsa-pss', { modulusLength: 1024, hashAlgorithm: 'none' }],
    ['rsa-pss', { modulusLength: 1024, mgf1HashAlgorithm: 'none' }],
    ['rsa-pss', { modulusLength: 1024, saltLength: -1 }],
    ['rsa-pss', { modulusLength: 1024, hashAlgorithm: 1 }],
    ['dh'],
    ['dh', {}],
    ['dh', { group: 'modp1' }],
    ['dh', { group: 'modp99' }],
    ['dh', { group: 1 }],
    ['dh', { group: 'modp1', prime }],
    ['dh', { group: 'modp1', primeLength: 3 }],
    ['dh', { group: 'modp1', generator: 2 }],
    ['dh', { prime, primeLength: 3 }],
    ['dh', { prime: 'text' }],
    ['dh', { prime, generator: 5 }],
    ['dh', { prime: Buffer.from([23]) }],
    ['dh', { prime: Buffer.alloc(1300, 1) }],
    ['dh', { primeLength: 512 }],
    ['dh', { primeLength: 512, generator: 5 }],
    ['dh', { primeLength: 512, generator: 1 }],
    ['dh', { primeLength: 64 }],
    ['dh', { primeLength: -1 }],
    ['dh', { primeLength: 512, generator: '2' }],
    ['none'],
  ];
  for (const [type, options] of cases) {
    const shown = Object.entries(options ?? {}).map(([name, value]) => `${name}: ${String(value).length < 20 ? value : '…'}`);
    attempt(`${type} ${shown.join()}`, () => about(generate(type, options)));
  }
  attempt('encoded', () => {
    const { publicKey, privateKey } = generateKeyPairSync('dsa', {
      modulusLength: 1024,
      divisorLength: 160,
      publicKeyEncoding: { type: 'spki', format: 'pem' },
      privateKeyEncoding: { type: 'pkcs8', format: 'der' },
    });
    return [publicKey.split('\n')[0], createPrivateKey({ key: privateKey, format: 'der', type: 'pkcs8' }).type];
  });
}

function secrets(): void {
  const prime = getDiffieHellman('modp5').getPrime();
  const [own, other, second, third] = [
    generateKeyPairSync('dh', { group: 'modp5' }),
    generateKeyPairSync('dh', { prime }),
    generateKeyPairSync('dh', { prime, generator: 5 }),
    generateKeyPairSync('x448'),
  ];
  for (const { publicKey, privateKey } of [other, second, third]) {
    attempt('shared', () => {
      const secret = diffieHellman({ privateKey: own.privateKey, publicKey });
      return [secret.length, secret.equals(diffieHellman({ privateKey, publicKey: own.publicKey }))];
    });
  }
  const pair = { privateKey: createPrivateKey(KEYS.x448), publicKey: createPublicKey(KEYS.other) };
  console.log(diffieHellman(pair).toString('hex'));
  const zeros = createPublicKey({ key: { kty: 'OKP', crv: 'X448', x: Buffer.alloc(56).toString('base64url') }, format: 'jwk' });
  attempt('zeros', () => diffieHellman({ ...pair, publicKey: zeros }));
}

async function asynchronous(): Promise<void> {
  const make = promisify(generateKeyPair);
  console.log(about(await make('dsa', { modulusLength: 1024, divisorLength: 160 })));
  console.log(about(await make('dh', { primeLength: 512 })));
  console.log(about(await make('dh', { group: 'modp2' })));
  const wrong = await make('dsa', { modulusLength: 512, divisorLength: 160 }).catch((error: Error) => error.message);
  console.log(wrong);
  for (const [name, hash] of [['dsa', 'md5'], ['dsa', 'sha1'], ['ed448', 'sha1'], ['ed448', null], ['x448', null]] as const) {
    await new Promise<void>((resolve) => {
      sign(hash, DATA, KEYS[name], (error, signature) => {
        console.log(name, hash, error?.message ?? (signature.length > 40));
        resolve();
      });
    });
  }
}

async function web(): Promise<void> {
  const key = createPrivateKey(KEYS.ed448);
  const own = await subtle.importKey('pkcs8', key.export({ type: 'pkcs8', format: 'der' }), 'Ed448', true, ['sign']);
  const raw = createPublicKey(key).export({ type: 'spki', format: 'der' }).subarray(12);
  const open = await subtle.importKey('raw', raw, 'Ed448', true, ['verify']);
  const signature = await subtle.sign({ name: 'Ed448' }, own, DATA);
  console.log(own.algorithm, Buffer.from(signature).equals(sign(null, DATA, key)));
  console.log(await subtle.verify('Ed448', open, signature, DATA), await subtle.verify('Ed448', open, DATA, DATA));
  console.log(await subtle.exportKey('jwk', own));
  const context = { name: 'Ed448', context: Buffer.from('x') };
  console.log(await subtle.sign(context, own, DATA).catch((error: Error) => [error.name, error.message]));
  console.log(await subtle.importKey('raw', DATA, 'X448', true, []).catch((error: Error) => [error.name, error.message]));
  const [first, second] = [
    (await subtle.generateKey('X448', false, ['deriveBits'])) as CryptoKeyPair,
    (await subtle.generateKey({ name: 'X448' }, true, ['deriveBits', 'deriveKey'])) as CryptoKeyPair,
  ];
  console.log(Object.keys(first), first.privateKey.usages, second.privateKey.usages);
  const bits = await subtle.deriveBits({ name: 'X448', public: first.publicKey }, second.privateKey, 448);
  const others = await subtle.deriveBits({ name: 'X448', public: second.publicKey }, first.privateKey, 448);
  console.log(bits.byteLength, Buffer.from(bits).equals(Buffer.from(others)));
}

export async function main(): Promise<void> {
  keys();
  encryptedPem();
  signatures();
  salts();
  newKeys();
  secrets();
  await asynchronous();
  await web();
}
