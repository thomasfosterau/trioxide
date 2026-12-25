// Requests each of the URLs in `URLS` through `node:https` and says what came of it.

import { once } from 'node:events';
import type { ClientRequest, IncomingMessage } from 'node:http';
import https, { Agent, get, globalAgent, request, type RequestOptions } from 'node:https';
import type { TLSSocket } from 'node:tls';

const { ASKING, CA, CERT, EXPIRED, EXPIRED_CA, KEY, SELF, URLS } = process.env as Record<string, string>;
const urls = URLS.split(' ');
const [right] = urls;

async function text(response: IncomingMessage): Promise<string> {
  let all = '';
  for await (const chunk of response.setEncoding('utf8')) all += chunk;
  return all;
}

async function show(own: ClientRequest): Promise<void> {
  try {
    const [response] = (await once(own, 'response')) as [IncomingMessage];
    const { encrypted, authorized, authorizationError, alpnProtocol, ...socket } = response.socket as TLSSocket;
    console.log(response.statusCode, response.headers['x-connection'], Boolean(socket));
    console.log(encrypted, authorized, authorizationError, alpnProtocol, (response.socket as TLSSocket).getProtocol());
    const body = await text(response);
    console.log(body.length, body.slice(0, 200));
  } catch (error) {
    const { name, code, message } = error as Error & { code: string };
    // OpenSSL's messages have its line numbers.
    console.log(name, code, code === 'EPROTO' ? '' : message);
  }
}

for (const url of urls) {
  await show(get(url, { ca: CA }));
  await show(get(url, { rejectUnauthorized: false, agent: false }));
}
for (const url of urls) await show(get(url, { ca: SELF, agent: false }));
for (const url of urls) await show(get(url, { ca: SELF, agent: false, servername: 'other.example' }));
await show(get(EXPIRED, { ca: EXPIRED_CA }));
await show(get(EXPIRED, { ca: EXPIRED_CA, rejectUnauthorized: false }));

// The answer and the end of the connection arrive together, but the program sees the answer first.
const late = get(right, { ca: CA, agent: false });
let hasEnded = false;
late.once('socket', (socket) => {
  socket.once('end', () => (hasEnded = true));
  socket.once('secureConnect', () => setImmediate(() => {
    const until = Date.now() + 300;
    while (Date.now() < until);
  }));
});
await once(late, 'response');
console.log('ended', hasEnded);
late.destroy();

const options: RequestOptions = { ca: CA, agent: new Agent({ keepAlive: true, maxSockets: 1 }) };
for (let i = 0; i < 3; i++) {
  const own = request(`${right}big`, { ...options, method: 'POST' });
  const closed = once(own, 'close');
  own.write('x'.repeat(100_000));
  own.end('last');
  await show(own);
  await closed;
  console.log('reused', own.reusedSocket);
}
(options.agent as Agent).destroy();

const { hostname, port } = new URL(right);
await show(get({ hostname: '127.0.0.1', port, ca: CA, servername: hostname, minVersion: 'TLSv1.3' }));
await show(get({ hostname, port, ca: CA, maxVersion: 'TLSv1.2', ALPNProtocols: ['http/1.1'] }));
await show(get({ hostname, port, ca: CA, headers: { host: 'other.example' } }));

for (const own of [{ cert: CERT, key: KEY }, {}]) {
  const [response] = (await once(get(ASKING, { ca: [CA], ...own }), 'response')) as [IncomingMessage];
  console.log(await text(response));
}

for (const act of [
  () => get('http://localhost'),
  () => get(right, { ca: CA, minVersion: 'x' as never }),
  () => get(right, { cert: 'x', key: 'y' }),
]) {
  try {
    act();
  } catch (error) {
    console.log((error as Error).name, (error as { code: string }).code, (error as Error).message);
  }
}
console.log(https.globalAgent === globalAgent, globalAgent.options.defaultPort, globalAgent.protocol, globalAgent.keepAlive);
console.log(new Agent().getName({ host: 'a', port: 1, ca: 'b', servername: 'c', rejectUnauthorized: false }));
console.log(new Agent().getName({ ca: ['x', Buffer.from('y')], key: 'k', ALPNProtocols: ['h2'], maxVersion: 'TLSv1.2' }));
globalAgent.destroy();
