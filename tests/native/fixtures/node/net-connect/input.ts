// The options of `net.connect` that say how the connection is made.

import { once } from 'node:events';
import net from 'node:net';
import type { AddressInfo, NetConnectOpts, Socket, TcpNetConnectOpts } from 'node:net';

type Found = (error: NodeJS.ErrnoException | null, address: unknown, family?: number) => void;

let port = 0;

/** Leaves out what differs from run to run. */
const shown = (value: unknown) => String(value).replaceAll(String(port), 'PORT');

function told(error: NodeJS.ErrnoException & { errors?: Error[]; localAddress?: string }): string {
  const { code, name, message, errors = [], localAddress = '' } = error;
  return shown([name, code, message, localAddress, ...errors.map((own) => own.message)].join(' | '));
}

function tryIt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    console.log(label, told(error as NodeJS.ErrnoException));
  }
}

/** Connects, and says all that happened. */
async function connect(label: string, options: Partial<TcpNetConnectOpts>): Promise<void> {
  console.log(`--- ${label}`);
  const socket: Socket = net.connect({ port, ...options } as NetConnectOpts);
  socket.on('lookup', (error, address, family, host) => console.log('lookup', error?.code, address, family, host));
  for (const name of ['connectionAttempt', 'connectionAttemptFailed']) {
    socket.on(name, (address, _port, family, error) => {
      console.log(name, address, family, error === undefined ? '' : told(error));
    });
  }
  socket.on('error', (error) => console.log('error', told(error)));
  socket.on('connect', () => {
    console.log('connected from', socket.localAddress, 'to', socket.remoteAddress);
    socket.end();
  });
  socket.resume();
  await once(socket, 'close').catch(() => once(socket, 'close'));
  console.log(shown(socket.autoSelectFamilyAttemptedAddresses));
}

const lookingUp = (answer: (options: Record<string, unknown>, callback: Found) => void) =>
  ((host: string, options: Record<string, unknown>, callback: Found) => {
    console.log('asked for', host, options);
    setImmediate(() => answer(options, callback));
  }) as unknown as net.LookupFunction;

export async function main(): Promise<void> {
  const server = net.createServer((socket) => socket.on('error', () => {}).end());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  ({ port } = server.address() as AddressInfo);

  await connect('an address', { host: '127.0.0.1' });
  await connect('from an address', { host: '127.0.0.1', localAddress: '127.0.0.2' });
  await connect('from one that is not here', { host: '127.0.0.1', localAddress: '192.0.2.1' });
  await connect('a family', { host: 'localhost', family: 4 });
  await connect('one address', { host: 'some.host', family: 4, lookup: lookingUp((_, done) => done(null, '127.0.0.1', 4)) });
  await connect('several addresses', {
    host: 'some.host',
    lookup: lookingUp((_, done) =>
      done(null, [
        { address: '127.0.0.3', family: 4 },
        { address: '127.0.0.4', family: 4 },
        { address: '127.0.0.1', family: 4 },
        { address: '127.0.0.3', family: 4 },
      ])),
  });
  await connect('none that answers', {
    host: 'some.host',
    autoSelectFamilyAttemptTimeout: 5000,
    lookup: lookingUp((_, done) =>
      done(null, [
        { address: '127.0.0.3', family: 4 },
        { address: '127.0.0.4', family: 4 },
      ])),
  });
  await connect('no family of its own', {
    host: 'some.host',
    autoSelectFamily: false,
    lookup: lookingUp((_, done) => done(null, '127.0.0.1', 4)),
  });
  await connect('no address', { host: 'some.host', lookup: lookingUp((_, done) => done(null, [{ address: 'x', family: 4 }])) });
  await connect('no family', { host: 'some.host', family: 4, lookup: lookingUp((_, done) => done(null, '127.0.0.1', 5)) });
  await connect('not found', {
    host: 'some.host',
    lookup: lookingUp((_, done) => done(Object.assign(new Error('not here'), { code: 'ENOTFOUND' }), undefined)),
  });

  tryIt('localAddress', () => net.connect({ port, host: '127.0.0.1', localAddress: 'here' }));
  tryIt('localPort', () => net.connect({ port, host: '127.0.0.1', localPort: 'a' as unknown as number }));
  tryIt('lookup', () => net.connect({ port, host: 'x', lookup: 5 as unknown as net.LookupFunction }));
  tryIt('autoSelectFamily', () => net.connect({ port, host: 'x', autoSelectFamily: 1 as unknown as boolean }));
  tryIt('attempt timeout', () => net.connect({ port, host: 'x', autoSelectFamilyAttemptTimeout: 0 }));
  tryIt('fd', () => new net.Socket({ fd: -1 }));

  // One that is destroyed at once doesn't keep the program running.
  const given = net.connect({ port, host: '127.0.0.1' });
  given.on('connect', () => console.log('never')).destroy();
  await once(given, 'close');
  server.close();
  await once(server, 'close');
  console.log('closed');
}
