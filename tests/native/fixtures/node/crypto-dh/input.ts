// Primes and the Diffie-Hellman key exchange of `node:crypto`.

import {
  DiffieHellman, checkPrime, checkPrimeSync, createDiffieHellman, createDiffieHellmanGroup, createHash, generatePrime,
  generatePrimeSync, getDiffieHellman,
} from 'node:crypto';

type Options = Parameters<typeof generatePrimeSync>[1];

function attempt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as Error & { code?: string };
    console.log(label, name, code, message);
  }
}

const bitsOf = (number: bigint) => number.toString(2).length;
const hashOf = (bytes: Buffer) => createHash('sha256').update(bytes).digest('hex').slice(0, 16);
const bytes = (...own: number[]) => Buffer.from(own);

function primes(): void {
  for (const [size, options] of [
    [1, {}],
    [2, {}],
    [3, {}],
    [4, {}],
    [3, { safe: true }],
    [4, { safe: true }],
    [6, { safe: true }],
    [16, { add: 12n, rem: 12n }],
    [8, { add: 1024n }],
    [16, { add: 0n }],
    [4, { add: 8n, rem: 5n }],
    [16, { safe: 1 }],
    [16, { add: 'x' }],
    [16, { add: -1n }],
    [1.5, {}],
  ] as [number, Options][]) {
    attempt(`${size}`, () => generatePrimeSync(size, { ...options, bigint: true } as Options));
  }
  for (const size of [40, 129, 512]) {
    const prime = generatePrimeSync(size, { bigint: true });
    console.log(bitsOf(prime), checkPrimeSync(prime), checkPrimeSync(prime, { checks: 10 }), checkPrimeSync(prime + 1n));
  }
  const safe = generatePrimeSync(128, { safe: true, bigint: true });
  console.log(bitsOf(safe), checkPrimeSync(safe), checkPrimeSync((safe - 1n) / 2n));
  const [one, other] = [
    generatePrimeSync(96, { add: 30n, rem: 7n, bigint: true }),
    generatePrimeSync(64, { add: 12n, safe: true, rem: Buffer.of(11), bigint: true }),
  ];
  console.log(one % 30n, bitsOf(one), other % 12n, bitsOf(other), checkPrimeSync(other >> 1n));
  const buffer = generatePrimeSync(17);
  console.log(buffer instanceof ArrayBuffer, buffer.byteLength, new Uint8Array(buffer)[0]);
  const known = [0n, 1n, 2n, 3n, 4n, 561n, 7919n, 2n ** 127n - 1n, 2n ** 521n - 1n, 2n ** 523n - 1n, (2n ** 61n - 1n) ** 2n];
  console.log(known.map((number) => checkPrimeSync(number)), checkPrimeSync(bytes()), checkPrimeSync(new Uint8Array([0, 7]).buffer));
  attempt('checks', () => checkPrimeSync(5n, { checks: -1 }));
  attempt('number', () => checkPrimeSync(5 as never));
  attempt('negative', () => checkPrimeSync(-5n));
  attempt('callback', () => checkPrime(5n, undefined as never));
}

async function callbacks(): Promise<void> {
  await new Promise<void>((resolve) => {
    checkPrime(97n, (...result) => {
      console.log(result);
      resolve();
    });
  });
  await new Promise<void>((resolve) => {
    generatePrime(64, { bigint: true }, (error, prime) => {
      console.log(error, bitsOf(prime));
      resolve();
    });
  });
  await new Promise<void>((resolve) => {
    generatePrime(1, (error) => {
      console.log(error?.message);
      resolve();
    });
  });
}

function groups(): void {
  for (const name of ['modp1', 'modp2', 'modp5', 'modp14', 'modp15', 'modp16', 'modp17', 'MODP18']) {
    const group = getDiffieHellman(name);
    console.log(name, hashOf(group.getPrime()), group.getGenerator(), group.verifyError);
  }
  const [alice, bob] = [createDiffieHellmanGroup('modp14'), createDiffieHellmanGroup('modp14')];
  attempt('public', () => alice.getPublicKey());
  attempt('private', () => alice.getPrivateKey());
  const keys = [alice.generateKeys(), bob.generateKeys()];
  const secret = alice.computeSecret(keys[1]);
  console.log(secret.equals(bob.computeSecret(keys[0])), secret.length, alice.getPrivateKey().length <= 29);
  console.log(alice.generateKeys('hex') === keys[0].toString('hex'), 'setPrivateKey' in alice);
  attempt('unknown', () => getDiffieHellman('modp3'));
  attempt('not a name', () => getDiffieHellman(5 as never));
}

function exchange(): void {
  const prime = getDiffieHellman('modp1').getPrime();
  const own = createDiffieHellman(prime, 5);
  own.setPrivateKey('0102030405060708090a0b0c0d0e0f', 'hex');
  console.log(own instanceof DiffieHellman, own.verifyError, hashOf(own.generateKeys()), own.getPrivateKey('base64'));
  console.log(hashOf(own.computeSecret(bytes(7))), own.computeSecret('0b', 'hex', 'hex').slice(0, 16));
  own.setPublicKey('05', 'hex');
  console.log(own.getPublicKey(), own.getPrime('hex').length, own.getGenerator('hex'));
  own.setPrivateKey(bytes(0));
  attempt('zero', () => own.getPrivateKey());
  attempt('no key', () => own.computeSecret(bytes(7)));

  const known = createDiffieHellman(getDiffieHellman('modp14').getPrime());
  known.setPrivateKey(bytes(3));
  const fits = (key: number) => {
    try {
      return known.computeSecret(bytes(key)).length > 0;
    } catch {
      return false;
    }
  };
  console.log(Array.from({ length: 40 }, (_, key) => key).filter((key) => !fits(key)));

  for (const modulus of [0, 1, 2, 3, 5, 7, 11, 13, 15, 22, 23, 59]) {
    const problems = [2, 5, 22].map((generator) => createDiffieHellman(bytes(modulus), generator).verifyError);
    console.log(modulus, problems);
  }
  const small = createDiffieHellman(bytes(23));
  small.setPrivateKey(bytes(3));
  attempt('small', () => small.computeSecret(bytes(4)));
  attempt('small', () => small.generateKeys());
  for (const key of [0, 1, 22, 23]) attempt(`key ${key}`, () => small.computeSecret(bytes(key)));
  for (const generator of [1, -1, 1.5, 'x', bytes(1), bytes(0, 2), {}]) {
    attempt('generator', () => createDiffieHellman(bytes(23), generator as never).getGenerator());
  }
  for (const size of [-1, 1, 100, 1.5, {}]) attempt('size', () => createDiffieHellman(size as never));
  attempt('text', () => createDiffieHellman('17', 'hex', '05', 'hex').getGenerator());
  attempt('text', () => createDiffieHellman('ab', 'x' as never).getPrime());
  attempt('key', () => small.computeSecret(5 as never));

  const [first, second] = [createDiffieHellman(512), createDiffieHellman(512, 5)];
  console.log(first.verifyError, second.verifyError, first.getPrime().length, second.getGenerator());
  const other = createDiffieHellman(first.getPrime(), first.getGenerator());
  first.generateKeys();
  other.generateKeys();
  console.log(first.computeSecret(other.getPublicKey()).equals(other.computeSecret(first.getPublicKey())));
  console.log(first.getPrivateKey().length, other.getPrivateKey().length <= 64);
}

export async function main(): Promise<void> {
  primes();
  await callbacks();
  groups();
  exchange();
}
