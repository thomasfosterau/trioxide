import { once } from 'node:events';
import { connect, createServer, isIP, type AddressInfo, type Server, type Socket } from 'node:net';

async function listening(server: Server): Promise<number> {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return (server.address() as AddressInfo).port;
}

async function text(socket: Socket): Promise<string> {
  let all = '';
  socket.setEncoding('utf8');
  for await (const chunk of socket) all += chunk;
  return all;
}

async function echo(): Promise<void> {
  const events: unknown[] = [];
  const server = createServer((socket) => {
    events.push('connection', socket.remoteAddress, socket.remoteFamily, socket.localPort === port);
    socket.pipe(socket);
    socket.on('close', (hadError) => events.push('server side closed', hadError));
  });
  const port = await listening(server);
  const socket = connect(port, '127.0.0.1');
  console.log(socket.connecting, socket.readyState);
  await once(socket, 'connect');
  console.log(socket.connecting, socket.readyState, socket.remotePort === port);
  socket.write('hello ');
  socket.end('wörld');
  console.log(await text(socket), socket.bytesWritten, socket.bytesRead);
  server.close();
  await once(server, 'close');
  console.log(server.listening, server.address(), events);
}

/** More than the system's buffers hold, so that both sides have to wait for the other. */
async function large(): Promise<void> {
  const size = 5_000_000;
  const server = createServer((socket) => {
    const chunk = Buffer.alloc(64 * 1024, 'x');
    let left = size;
    const more = () => {
      while (left > 0) {
        const part = chunk.subarray(0, Math.min(left, chunk.length));
        left -= part.length;
        if (!socket.write(part)) {
          socket.once('drain', more);
          return;
        }
      }
      socket.end();
    };
    more();
  });
  const socket = connect({ port: await listening(server), host: 'localhost' });
  let received = 0;
  for await (const chunk of socket) {
    received += chunk.length;
    if (received < 200_000) await new Promise((resolve) => setTimeout(resolve, 1));
  }
  console.log(received === size);
  await new Promise((resolve) => server.close(resolve));
}

async function failures(): Promise<void> {
  const server = createServer();
  const port = await listening(server);
  const other = createServer();
  other.listen(port, '127.0.0.1');
  const [taken] = await once(other, 'error').catch((error) => [error]);
  console.log(taken.code, taken.syscall, taken.message.replace(String(port), 'PORT'));
  await new Promise((resolve) => server.close(resolve));
  server.close((error) => console.log((error as NodeJS.ErrnoException).code, error?.message));

  const refused = connect(port, '127.0.0.1');
  const [error] = await once(refused, 'never').catch((problem) => [problem]);
  console.log(error.code, error.message.replace(String(port), 'PORT'), refused.destroyed);
  try {
    connect(70000);
  } catch (problem) {
    console.log((problem as NodeJS.ErrnoException).code, (problem as Error).message);
  }
}

async function timeouts(): Promise<void> {
  const server = createServer((socket) => {
    socket.on('error', () => {});
    socket.setTimeout(20, () => {
      console.log('timeout');
      socket.end('too slow');
    });
  });
  const socket = connect(await listening(server), '127.0.0.1');
  console.log(await text(socket));
  await new Promise((resolve) => server.close(resolve));
}

/** What doesn't keep the program running. */
async function unreferenced(): Promise<void> {
  const server = createServer().unref();
  await listening(server);
  console.log(isIP('::1'), isIP('1.2.3.4'), isIP('1.2.3'));
}

export async function main(): Promise<void> {
  await echo();
  await large();
  await failures();
  await timeouts();
  await unreferenced();
}
