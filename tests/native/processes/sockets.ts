// Sockets and servers that go to another process of the program, and come back.

import { fork } from 'node:child_process';
import dgram from 'node:dgram';
import { on, once } from 'node:events';
import http from 'node:http';
import net from 'node:net';
import type { AddressInfo } from 'node:net';

const isChild = process.argv[2] === 'child';

function child() {
  let kept: net.Socket | undefined;
  let count = 0;
  process.on('message', (message: { name: string }, handle: unknown) => {
    switch (message.name) {
      case 'socket': {
        const socket = handle as net.Socket;
        const isSocket = socket instanceof net.Socket;
        process.send!({ name: 'has', isSocket, port: typeof socket.remotePort });
        socket.on('data', (data) => socket.end(`child got ${data}`));
        break;
      }
      case 'keep':
        kept = handle as net.Socket;
        kept.write('kept');
        break;
      case 'let go':
        kept!.end(' and let go');
        break;
      case 'server': {
        const server = handle as net.Server;
        server.on('connection', (socket) => socket.end(`from the child's server ${++count}`));
        process.send!({ name: 'listening', family: (server.address() as AddressInfo).family });
        break;
      }
      case 'request':
        http
          .createServer((request, response) => response.end(`${request.method} ${request.url} by the child`))
          .emit('connection', handle);
        break;
      case 'packets': {
        const socket = handle as dgram.Socket;
        socket.on('message', (data, from) => socket.send(`child got ${data}`, from.port, from.address));
        process.send!({ name: 'bound', address: socket.address().address });
        break;
      }
      case 'nothing':
        process.send!({ name: 'nothing', handle: handle === undefined });
        break;
      case 'back':
        process.send!({ name: 'back' }, handle as net.Socket);
        break;
      case 'done':
        // It still has a server.
        process.exit(0);
    }
  });
}

async function text(stream: AsyncIterable<Buffer>) {
  let all = '';
  for await (const chunk of stream) all += chunk;
  return all;
}

async function main() {
  const other = fork(process.argv[1]!, ['child']);
  const messages = on(other, 'message');
  const answer = async () => {
    const { value } = await messages.next();
    return value as [{ name: string }, unknown];
  };
  const listen = async (server: net.Server) => {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    return (server.address() as AddressInfo).port;
  };

  const server = net.createServer({ pauseOnConnect: true });
  const port = await listen(server);
  const connect = async () => {
    const client = net.connect(port, '127.0.0.1');
    const [socket] = (await once(server, 'connection')) as [net.Socket];
    return { client, socket };
  };

  {
    const { client, socket } = await connect();
    other.send({ name: 'socket' }, socket, (error) => console.log('sent', error));
    console.log(...(await answer()));
    client.write('hello');
    console.log(await text(client));
  }
  {
    // Messages stay in order, though sockets take longer.
    const pairs = [await connect(), await connect(), await connect()];
    for (const { socket } of pairs) {
      other.send({ name: 'socket' }, socket);
      other.send({ name: 'nothing' });
    }
    for (let i = 0; i < 6; i++) console.log((await answer())[0].name);
    for (const [index, { client }] of pairs.entries()) client.write(`${index}`);
    console.log(await Promise.all(pairs.map(({ client }) => text(client))));
  }
  {
    // The server counts and waits for what the other process has.
    const { client, socket } = await connect();
    other.send({ name: 'keep' }, socket);
    await once(client, 'data');
    const count = await new Promise((resolve) => server.getConnections((error, own) => resolve([error, own])));
    console.log('connections', count);
    let isClosed = false;
    const closed = once(server, 'close').then(() => (isClosed = true));
    server.close();
    await new Promise((resolve) => setTimeout(resolve, 50));
    console.log('closed before', isClosed);
    other.send({ name: 'let go' });
    console.log(await text(client));
    await closed;
    console.log('closed after', isClosed);
  }
  {
    const shared = net.createServer(() => console.log('not here'));
    const own = await listen(shared);
    other.send({ name: 'server' }, shared);
    console.log(...(await answer()));
    shared.close();
    await once(shared, 'close');
    for (let i = 0; i < 2; i++) console.log(await text(net.connect(own, '127.0.0.1')));
    // It is closed here, so nothing goes along.
    other.send({ name: 'nothing' }, shared);
    console.log(...(await answer()));
  }
  {
    const inner = net.createServer({ pauseOnConnect: true });
    const own = await listen(inner);
    inner.on('connection', (socket) => other.send({ name: 'request' }, socket));
    const response = await fetch(`http://127.0.0.1:${own}/path`, { headers: { connection: 'close' } });
    console.log(response.status, await response.text());
    inner.close();
  }
  {
    const socket = dgram.createSocket('udp4');
    socket.bind(0, '127.0.0.1');
    await once(socket, 'listening');
    const { port: own } = socket.address();
    other.send({ name: 'packets' }, socket);
    console.log(...(await answer()));
    socket.close();
    const client = dgram.createSocket('udp4');
    client.send('a packet', own, '127.0.0.1');
    const [data] = await once(client, 'message');
    console.log(`${data}`);
    client.close();
  }
  {
    // Two servers of one port, for each kind of address.
    const first = net.createServer((socket) => socket.end('first'));
    const own = await listen(first);
    const second = net.createServer().listen({ port: own, host: '::', ipv6Only: true });
    second.on('error', (error) => console.log(error.message.includes('EADDRINUSE')));
    await once(second, 'listening').catch(() => {});
    second.close();
    const third = net.createServer((socket) => socket.end('third')).listen(first);
    await once(third, 'listening');
    console.log((third.address() as AddressInfo).port === own);
    third.close();
    first.close();
  }
  for (const wrong of [{}, 'text', new Map()]) {
    try {
      other.send({ name: 'nothing' }, wrong as net.Socket);
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, `${error}`);
    }
  }
  {
    const another = net.createServer({ pauseOnConnect: true });
    const own = await listen(another);
    const client = net.connect(own, '127.0.0.1');
    const [socket] = (await once(another, 'connection')) as [net.Socket];
    other.send({ name: 'back' }, socket);
    const [message, handle] = await answer();
    console.log(message, handle instanceof net.Socket);
    (handle as net.Socket).end('went there and back');
    console.log(await text(client));
    another.close();
  }
  other.send({ name: 'done' });
  console.log(await once(other, 'exit'));
}

if (isChild) child();
else await main();
