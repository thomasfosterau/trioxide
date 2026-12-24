// Servers and clients of Unix sockets, for `net` and `http`.
import { once } from 'node:events';
import { existsSync, statSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { pipeline } from 'node:stream/promises';

const path = `/tmp/trioxide-test-${process.pid}.sock`;
const shown = (text: unknown) => String(text).replaceAll(path, 'PATH');
const mode = () => (statSync(path).mode & 0o777).toString(8);

function describe(error: any) {
  const { name, message, code, errno, syscall, address, port } = error;
  return [name, shown(message), code, errno, syscall, shown(address), port, 'port' in error];
}

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error: any) {
    console.log(name, error.name, error.code, shown(error.message));
  }
}

async function sockets() {
  const server = net.createServer({ allowHalfOpen: true }, async (socket) => {
    console.log('server', socket.address(), socket.remoteAddress, socket.remotePort, socket.localAddress);
    await pipeline(socket, socket);
  });
  server.listen(path);
  await once(server, 'listening');
  console.log(shown(server.address()), statSync(path).isSocket(), server.listening);

  const other = net.createServer().listen(path);
  console.log(...describe((await once(other, 'error'))[0]));

  const client = net.connect(path);
  client.on('connectionAttempt', () => console.log('never'));
  client.on('lookup', () => console.log('never'));
  console.log(client.connecting, client.pending);
  await once(client, 'connect');
  console.log(client.address(), client.remoteAddress, client.remoteFamily, client.readyState);
  client.setNoDelay().setKeepAlive(true, 1000);
  const big = Buffer.alloc(1 << 20, 'data');
  client.end(big);
  const parts: Buffer[] = [];
  for await (const part of client) parts.push(part);
  console.log(Buffer.concat(parts).equals(big), client.bytesRead, client.bytesWritten);

  const late = net.createConnection({ path }, () => late.destroy());
  await once(late, 'close');
  server.close();
  await once(server, 'close');
  console.log(existsSync(path), shown(server.address()));

  const missing = net.connect({ path });
  missing.on('connectionAttemptFailed', (at, port, family, error) => console.log(shown(at), port, family, error.code));
  console.log(...describe((await once(missing, 'error'))[0]));
  const folder = net.createServer().listen('/tmp/trioxide-no-folder/a.sock');
  console.log(...describe((await once(folder, 'error'))[0]));
}

async function options() {
  const server = net.createServer((socket) => socket.end('name'));
  server.listen({ path, readableAll: true, writableAll: true, backlog: 5 });
  await once(server, 'listening');
  console.log(mode());
  server.close();
  await once(server, 'close');
  server.listen({ path, readableAll: true });
  await once(server, 'listening');
  console.log(mode());
  server.close();
  await once(server, 'close');

  if (process.platform === 'linux') {
    const name = `\0trioxide-test-${process.pid}`;
    server.listen(name);
    await once(server, 'listening');
    console.log(server.address() === name);
    const [data] = await once(net.connect(name), 'data');
    console.log(String(data));
    server.close();
  }
  attempt('abstract', () => net.createServer().listen({ path: '\0a', readableAll: true }));
  attempt('number', () => net.connect({ path: 5 as any }));
  attempt('number', () => net.createServer().listen({ path: 5 as any }));
  attempt('empty', () => net.createServer().listen({ path: '' }));
  attempt('nothing', () => net.connect({} as any));
}

async function requests() {
  const server = http.createServer((request, response) => {
    console.log(request.method, request.url, request.headers, request.socket.remoteAddress);
    request.pipe(response);
  });
  server.listen(path);
  await once(server, 'listening');
  const agent = new http.Agent({ keepAlive: true });
  for (const body of ['one', 'two']) {
    const request = http.request({ socketPath: path, path: '/x?y', method: 'POST', agent });
    request.end(body);
    console.log(shown(Object.keys(agent.sockets)), shown(request.socketPath));
    const [response] = await once(request, 'response');
    let text = '';
    for await (const part of response) text += part;
    console.log(response.statusCode, text, request.reusedSocket);
    await new Promise(setImmediate);
  }
  agent.destroy();
  server.close();
  await once(server, 'close');
  const failed = http.get({ socketPath: path, agent: false });
  console.log(...describe((await once(failed, 'error'))[0]));
}

export async function main() {
  await sockets();
  await options();
  await requests();
}
