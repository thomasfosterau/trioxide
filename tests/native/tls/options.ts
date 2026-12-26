// The rarer options of `node:tls`: lists of revoked certificates, PKCS#12, algorithms and resuming
// sessions.

import { Agent, createServer as createHttpsServer, get } from 'node:https';
import type { AddressInfo, Server } from 'node:net';
import { connect, createSecureContext, createServer, TLSSocket, type ConnectionOptions, type SecureContextOptions, type TlsOptions } from 'node:tls';

const env = process.env as Record<string, string>;
const { CA, CERT, KEY, REVOKED, REVOKED_KEY, CRL, OLD_CRL } = env;
const [PFX, OPEN_PFX, OLD_PFX, NO_KEY_PFX] = ['PFX', 'OPEN_PFX', 'OLD_PFX', 'NO_KEY_PFX'].map((name) => Buffer.from(env[name]!, 'base64'));
const identity = { key: KEY, cert: CERT };
const revoked = { key: REVOKED_KEY, cert: REVOKED };
const passphrase = 'secret';
type Failure = Error & { code?: string };

function show(...values: unknown[]): void {
  console.log(...values);
}

function described(error: unknown): string {
  const { name, code, message } = error as Failure;
  return `${name} ${code} ${code?.startsWith('ERR_SSL') ? '' : message}`;
}

async function listen(server: Server): Promise<number> {
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return (server.address() as AddressInfo).port;
}

/** What both sides say of connections with these options, one after the other. */
async function talk(title: string, options: TlsOptions, clients: (() => ConnectionOptions)[], isBrief = false) {
  const log: unknown[] = [];
  const server = createServer(options, (socket) => {
    log.push(['server', socket.authorized, socket.authorizationError, socket.isSessionReused()]);
    socket.on('error', () => {});
    socket.end('x');
  });
  server.on('tlsClientError', (error: Failure) => log.push(['refused', isBrief || error.code]));
  const port = await listen(server);
  for (const client of clients) {
    const socket = connect({ port, host: '127.0.0.1', servername: 'localhost', ca: CA, ...client() });
    socket.on('secureConnect', () => {
      const { authorized, authorizationError } = socket;
      const [session, group] = [Buffer.isBuffer(socket.getSession()), socket.getEphemeralKeyInfo()];
      log.push(['client', authorized, authorizationError, socket.getProtocol(), socket.isSessionReused(), session]);
      if (client().ecdhCurve) log.push(group);
    });
    socket.on('session', (session) => (last = session));
    socket.on('error', (error) => log.push(isBrief ? 'failed' : described(error)));
    socket.resume();
    await new Promise((resolve) => socket.on('close', resolve));
    while (!log.some((entry) => /^(server|refused)/.test(String(entry)))) {
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    // The sides aren't always done in the same order.
    show(title, log.splice(0).sort((a, b) => (String(a) < String(b) ? -1 : 1)));
  }
  server.close();
}
let last: Buffer | undefined;

const contexts: [string, unknown][] = [
  ['crl', 'x'], ['crl', 1], ['crl', [CRL, Buffer.from(CRL!)]], ['crl', [CRL, 1]],
  ['pfx', 'zz'], ['pfx', 1], ['pfx', PFX], ['pfx', OPEN_PFX], ['pfx', [{ buf: PFX, passphrase }, OPEN_PFX]],
  ...['x', '', 1, 'auto', 'P-256:X25519', 'prime256v1', 'secp384r1:x', 'p-384'].map((it) => ['ecdhCurve', it] as [string, unknown]),
  ...['x', '', 1, 'RSA-PSS+SHA256', 'rsa_pss_rsae_sha256:ECDSA+SHA256', 'RSA+SHA1', 'ed25519', 'RSA-PSS+SHA256:x'].map((it) => ['sigalgs', it] as [string, unknown]),
];
const attempts: SecureContextOptions[] = [
  ...contexts.map(([name, value]) => ({ [name]: value })),
  { pfx: PFX, passphrase }, { pfx: PFX, passphrase: 'wrong' }, { pfx: [{ buf: PFX! }], passphrase },
  { pfx: PFX, passphrase: 1 as never }, { pfx: OPEN_PFX, passphrase: '' }, { pfx: OLD_PFX, passphrase },
  { pfx: NO_KEY_PFX, passphrase },
];
for (const options of attempts) {
  try {
    show(createSecureContext(options).constructor.name);
  } catch (error) {
    show(described(error));
  }
}

await talk('revoked servers', identity, [
  () => ({ crl: CRL }), () => ({ crl: OLD_CRL }), () => ({ crl: OLD_CRL, rejectUnauthorized: false }),
]);
await talk('revoked servers', revoked, [() => ({ crl: CRL }), () => ({ crl: CRL, rejectUnauthorized: false }), () => ({})]);
const mutual = { ...identity, requestCert: true, ca: CA, crl: CRL };
await talk('revoked clients', { ...mutual, rejectUnauthorized: false }, [
  () => revoked, () => identity, () => ({}), () => ({ pfx: PFX, passphrase }),
]);
await talk('pfx', { pfx: PFX, passphrase }, [() => ({}), () => ({ ca: undefined })]);

const [sha256, sha384] = ['RSA-PSS+SHA256', 'RSA-PSS+SHA384'];
await talk('sigalgs', { ...identity, sigalgs: sha256 }, [
  () => ({ sigalgs: sha384 }), () => ({ sigalgs: sha256 }), () => ({ sigalgs: `${sha384}:${sha256}`, maxVersion: 'TLSv1.2' }),
  () => ({ sigalgs: sha384, maxVersion: 'TLSv1.2' }),
], true);
await talk('ecdhCurve', { ...identity, ecdhCurve: 'P-256' }, [
  () => ({ maxVersion: 'TLSv1.2', ecdhCurve: 'P-256' }), () => ({ ecdhCurve: 'P-384' }), () => ({ ecdhCurve: 'P-384:P-256' }),
]);

for (const maxVersion of ['TLSv1.2', 'TLSv1.3'] as const) {
  await talk(`resuming ${maxVersion}`, identity, [
    () => ({ maxVersion }), () => ({ maxVersion, session: last }), () => ({ maxVersion, session: Buffer.from('unknown') }),
  ]);
}
await talk('resuming with a problem', identity, [
  () => ({ ca: undefined, rejectUnauthorized: false }), () => ({ ca: undefined, rejectUnauthorized: false, session: last }),
  () => ({ ca: undefined, session: last }),
]);

for (const maxCachedSessions of [undefined, 0]) {
  const server = createHttpsServer(identity, ({ socket }, response) => {
    response.setHeader('connection', 'close');
    response.end(String((socket as TLSSocket).isSessionReused()));
  });
  const port = await listen(server);
  const agent = new Agent({ ca: CA, maxCachedSessions });
  for (let count = 0; count < 3; count++) {
    await new Promise((resolve) => {
      get({ port, host: '127.0.0.1', servername: 'localhost', agent }, (response) => {
        response.on('data', (data) => show('https', maxCachedSessions, String(data)));
        response.on('end', () => setTimeout(resolve, 20));
      });
    });
  }
  server.close();
}

try {
  connect({ port: 1, session: 1 as never });
} catch (error) {
  show(described(error));
}
