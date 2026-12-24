// PKCS#12, for the option `pfx` of `node:tls`: a key with its certificates in one encrypted file.
//
// Only what is encrypted with AES can be read, as OpenSSL 3 and Windows write it by default. Node
// refuses most older files too, because their certificates are encrypted with RC2.

import { Buffer } from 'buffer';
import { createDecipheriv } from 'internal/crypto/cipher';
import { pbkdf2Sync } from 'internal/crypto/derive';
import { createHash, createHmac } from 'internal/crypto/hash';
import { codedError } from 'internal/errors';
import { provide } from 'internal/optional';

const [INTEGER, OCTETS, SEQUENCE, CONTENT] = [0x02, 0x04, 0x30, 0xa0];

/** Object identifiers, as they are encoded. */
const DATA = '2a864886f70d010701';
const ENCRYPTED_DATA = '2a864886f70d010706';
const PBES2 = '2a864886f70d01050d';
const LOCAL_KEY_ID = '2a864886f70d010915';
const BAGS = '2a864886f70d010c0a01';
const DIGESTS = {
  __proto__: null,
  '2b0e03021a': 'sha1',
  '608648016503040204': 'sha224',
  '608648016503040201': 'sha256',
  '608648016503040202': 'sha384',
  '608648016503040203': 'sha512',
};
const HMACS = {
  __proto__: null,
  '2a864886f70d0207': 'sha1',
  '2a864886f70d0208': 'sha224',
  '2a864886f70d0209': 'sha256',
  '2a864886f70d020a': 'sha384',
  '2a864886f70d020b': 'sha512',
};
const CIPHERS = {
  __proto__: null,
  '608648016503040102': ['aes-128-cbc', 16],
  '608648016503040116': ['aes-192-cbc', 24],
  '60864801650304012a': ['aes-256-cbc', 32],
};

const unsupported = () =>
  codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', 'Unsupported PKCS12 PFX data');
const failed = (message) => codedError(Error, 'ERR_CRYPTO_OPERATION_FAILED', message);

/** The elements in DER one after the other: their tags and what is in them. */
function elements(bytes) {
  const list = [];
  let position = 0;
  while (position < bytes.length) {
    const tag = bytes[position];
    let length = bytes[position + 1];
    let start = position + 2;
    if (length >= 0x80) {
      const count = length & 0x7f;
      if (count === 0 || count > 4 || start + count > bytes.length) throw new Error('not enough data');
      length = bytes.readUIntBE(start, count);
      start += count;
    }
    position = start + length;
    if (!(position <= bytes.length)) throw new Error('not enough data');
    list.push({ tag, body: bytes.subarray(start, position) });
  }
  return list;
}

/** What is in an element, which has to have this tag. */
function body(element, tag) {
  if (element === undefined) throw new Error('field missing');
  if (element.tag !== tag) throw new Error('wrong tag');
  return element.body;
}
const sequence = (element) => elements(body(element, SEQUENCE));
const idOf = (element) => body(element, 0x06).toString('hex');
const numberOf = (element) => Number(`0x${body(element, INTEGER).toString('hex')}`);

/** Decrypts what an algorithm and its parameters have encrypted. */
function decrypt([algorithm, parameters], encrypted, passphrase) {
  if (idOf(algorithm) !== PBES2) throw unsupported();
  const [derivation, encryption] = sequence(parameters).map(sequence);
  const [salt, rounds, ...others] = sequence(derivation[1]);
  const pseudoRandom = others.find(({ tag }) => tag === SEQUENCE);
  const digest = pseudoRandom === undefined ? 'sha1' : HMACS[idOf(sequence(pseudoRandom)[0])];
  const cipher = CIPHERS[idOf(encryption[0])];
  if (digest === undefined || cipher === undefined) throw unsupported();
  const [name, length] = cipher;
  const key = pbkdf2Sync(passphrase, body(salt, OCTETS), numberOf(rounds), length, digest);
  const decipher = createDecipheriv(name, key, body(encryption[1], OCTETS));
  return Buffer.concat([decipher.update(encrypted), decipher.final()]);
}

/** The key for the check of a file, as appendix B of RFC 7292 derives it. */
function checkKey(digest, password, salt, rounds) {
  const size = digest === 'sha384' || digest === 'sha512' ? 128 : 64;
  const fill = (bytes) => Buffer.alloc(Math.ceil(bytes.length / size) * size, bytes);
  const parts = [Buffer.alloc(size, 3), salt, password].map((it) => (it.length === 0 ? it : fill(it)));
  let key = createHash(digest).update(Buffer.concat(parts)).digest();
  for (let round = 1; round < rounds; round++) key = createHash(digest).update(key).digest();
  return key;
}

function check(content, data, passphrase) {
  const [info, salt, rounds] = sequence(data);
  const [algorithm, expected] = sequence(info);
  const digest = DIGESTS[idOf(sequence(algorithm)[0])];
  if (digest === undefined) throw unsupported();
  const text = `${passphrase}\0`;
  const password = Buffer.alloc(text.length * 2);
  for (let index = 0; index < text.length; index++) password.writeUInt16BE(text.charCodeAt(index), index * 2);
  // No passphrase at all isn't an empty one.
  const passwords = passphrase.length === 0 ? [Buffer.alloc(0), password] : [password];
  const isRight = passwords.some((it) => {
    const key = checkKey(digest, it, body(salt, OCTETS), rounds === undefined ? 1 : numberOf(rounds));
    return createHmac(digest, key).update(content).digest().equals(body(expected, OCTETS));
  });
  if (!isRight) throw new Error('mac verify failure');
}

/** The content of a part of the file. */
function open(part, passphrase) {
  const [type, content] = sequence(part);
  const [inner] = elements(body(content, CONTENT));
  if (idOf(type) === DATA) return body(inner, OCTETS);
  if (idOf(type) !== ENCRYPTED_DATA) throw unsupported();
  const [, info] = sequence(inner);
  const [, algorithm, encrypted] = sequence(info);
  return decrypt(sequence(algorithm), encrypted.body, passphrase);
}

/** Collects the keys and certificates in a part. */
function collect(content, passphrase, found) {
  for (const bag of sequence(elements(content)[0])) {
    const [type, value, attributes] = sequence(bag);
    const kind = idOf(type);
    const [inner] = elements(body(value, CONTENT));
    const own = attributes && elements(attributes.body).map(sequence).find(([id]) => idOf(id) === LOCAL_KEY_ID);
    const id = own && own[1].body.toString('hex');
    if (kind === `${BAGS}01`) found.keys.push({ id, bytes: encode(inner) });
    else if (kind === `${BAGS}02`) {
      const [algorithm, encrypted] = sequence(inner);
      found.keys.push({ id, bytes: decrypt(sequence(algorithm), body(encrypted, OCTETS), passphrase) });
    } else if (kind === `${BAGS}03`) {
      const [certificate] = elements(body(sequence(inner)[1], CONTENT));
      found.certificates.push({ id, bytes: body(certificate, OCTETS) });
    } else if (kind === `${BAGS}06`) collect(encode(inner), passphrase, found);
  }
}

/** An element as DER again. */
function encode({ tag, body: bytes }) {
  const { length } = bytes;
  if (length < 0x80) return Buffer.concat([Buffer.from([tag, length]), bytes]);
  const digits = Buffer.alloc(4);
  digits.writeUInt32BE(length);
  const used = digits.subarray(digits.findIndex((it) => it !== 0));
  return Buffer.concat([Buffer.from([tag, 0x80 | used.length]), used, bytes]);
}

function toPem(label, bytes) {
  const lines = bytes.toString('base64').match(/.{1,64}/g).join('\n');
  return `-----BEGIN ${label}-----\n${lines}\n-----END ${label}-----\n`;
}

/** The certificate and its key in a file, and the other certificates, all as PEM. */
provide('pfx', (bytes, passphrase = '') => {
  const [, authenticated, data] = sequence(elements(bytes)[0]);
  const content = open(authenticated, '');
  if (data !== undefined) check(content, data, passphrase);
  const found = { keys: [], certificates: [] };
  for (const part of sequence(elements(content)[0])) collect(open(part, passphrase), passphrase, found);
  const [key] = found.keys;
  if (key === undefined) throw failed('Unable to load private key from PFX data');
  const { certificates } = found;
  const own = certificates.find(({ id }) => id !== undefined && id === key.id) ?? certificates[0];
  if (own === undefined) throw failed('Unable to load PFX certificate');
  const others = certificates.filter((it) => it !== own);
  return {
    identity: [toPem('CERTIFICATE', own.bytes), toPem('PRIVATE KEY', key.bytes)],
    others: others.map((it) => toPem('CERTIFICATE', it.bytes)),
  };
});
