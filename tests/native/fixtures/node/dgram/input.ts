import dgram, { createSocket, Socket, type SocketType } from 'node:dgram';
import { once } from 'node:events';

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

async function bound(type: SocketType, address: string) {
  const socket = createSocket(type);
  socket.bind(0, address);
  await once(socket, 'listening');
  return socket;
}

const shown = ({ port, ...rest }: any) => ({ port: typeof port, ...rest });

export async function main() {
  console.log(Object.keys(dgram).filter((name) => !name.startsWith('_')), new Socket('udp4') instanceof Socket, createSocket('udp6').type);

  const server = createSocket('udp4');
  console.log(server.bind({ port: 0, address: '127.0.0.1' }, () => console.log('bound')) === server);
  await once(server, 'listening');
  console.log(shown(server.address()));
  server.on('message', (message, from) => {
    server.send([message, Buffer.from(' '), 'back'] as any, from.port, from.address);
  });

  const client = createSocket('udp4', (message, from) => console.log('got', String(message), shown(from)));
  const { port } = server.address();
  client.send('hello', port, (error, size) => console.log('sent', error, size));
  await once(client, 'message');
  client.send(new Uint8Array([97, 98, 99, 100]), 1, 2, port, '127.0.0.1');
  await once(client, 'message');
  client.send(['a', new Uint8Array([98])], port, 'localhost');
  await once(client, 'message');
  client.send([], port);
  await once(client, 'message');
  client.send('ü'.repeat(1000), port);
  const [large] = await once(client, 'message');
  console.log(large.length);
  attempt('nobody', () => client.remoteAddress());

  // With one that it's connected to.
  const connected = createSocket('udp4');
  connected.connect(port, '127.0.0.1', () => console.log('connected'));
  attempt('again', () => connected.connect(port));
  await once(connected, 'connect');
  console.log(shown(connected.remoteAddress()), shown(connected.address()));
  connected.send('direct', (error) => console.log(error));
  console.log(String((await once(connected, 'message'))[0]));
  connected.send(Buffer.from('a part'), 2, 4);
  console.log(String((await once(connected, 'message'))[0]));
  attempt('elsewhere', () => connected.send('a', 5, '127.0.0.1'));
  connected.disconnect();
  attempt('disconnected', () => connected.disconnect());
  connected.connect(port);
  await once(connected, 'connect');
  connected.close();

  // The options of a socket.
  attempt('broadcast', () => client.setBroadcast(true));
  attempt('ttl', () => client.setTTL(64));
  attempt('multicast ttl', () => client.setMulticastTTL(2));
  attempt('loopback', () => client.setMulticastLoopback(true));
  attempt('ttl of nothing', () => client.setTTL(0));
  attempt('ttl of too much', () => client.setMulticastTTL(1000));
  attempt('ttl of text', () => client.setTTL('5' as any));
  attempt('interface', () => client.setMulticastInterface('127.0.0.1'));
  attempt('no interface', () => client.setMulticastInterface('nothing'));
  attempt('buffer', () => client.setRecvBufferSize(10_000));
  attempt('buffer', () => client.getRecvBufferSize() >= 10_000);
  attempt('no buffer', () => client.setSendBufferSize(-1));
  attempt('queue', () => [client.getSendQueueSize(), client.getSendQueueCount()]);
  attempt('ref', () => client.ref() === client);

  const group = await bound('udp4', '0.0.0.0');
  attempt('no group', () => group.addMembership(''));
  attempt('not a group', () => group.addMembership('10.0.0.1', '127.0.0.1'));
  attempt('left', () => group.dropMembership('239.1.2.3', '127.0.0.1'));
  attempt('joined', () => group.addMembership('239.1.2.3', '127.0.0.1'));
  group.setMulticastInterface('127.0.0.1');
  group.send('to the group', group.address().port, '239.1.2.3');
  const [message, from] = await once(group, 'message');
  console.log(String(message), shown(from));
  attempt('left', () => group.dropMembership('239.1.2.3', '127.0.0.1'));
  await group[Symbol.asyncDispose]();

  // Before the system has a socket.
  const unbound = createSocket('udp4');
  attempt('early', () => unbound.setBroadcast(true));
  attempt('early', () => unbound.setTTL(5));
  attempt('early', () => unbound.address());

  // Errors, some of which are events.
  const second = createSocket('udp4');
  second.bind(port, '127.0.0.1');
  const [taken] = await once(second, 'error');
  console.log(taken.code, taken.syscall, taken.address, taken.port === port, taken.message.replace(String(port), 'port'));
  attempt('bound again', () => server.bind(0));
  const large6 = Buffer.alloc(70_000);
  client.send(large6, port, '127.0.0.1', (error: any) => console.log(error.code, error.syscall, error.address));
  await new Promise((resolve) => setTimeout(resolve, 20));
  attempt('type', () => createSocket('tcp' as any));
  attempt('port', () => client.send('a', 0));
  attempt('port', () => client.send('a', 70_000));
  attempt('data', () => client.send(5 as any, port));
  attempt('list', () => client.send(['a', 5] as any, port));
  attempt('address', () => client.send('a', port, 5 as any));
  attempt('offset', () => client.send(Buffer.from('ab'), 3, 1, port));
  attempt('length', () => client.send(Buffer.from('ab'), 1, 4, port));
  attempt('size', () => createSocket({ type: 'udp4', recvBufferSize: 'a' as any }));
  attempt('lookup', () => createSocket({ type: 'udp4', lookup: 5 as any }));

  // Its own way of finding addresses.
  const finding = createSocket({
    type: 'udp4',
    lookup: (name: string, family: any, callback: any) => {
      console.log('looking for', name, family);
      callback(null, '127.0.0.1', 4);
    },
  } as any);
  finding.send('found', port, 'some.where');
  console.log(String((await once(finding, 'message'))[0]));
  finding.close();

  const controller = new AbortController();
  const aborted = createSocket({ type: 'udp4', signal: controller.signal });
  aborted.on('close', () => console.log('aborted'));
  controller.abort();
  attempt('closed', () => aborted.close());
  await new Promise((resolve) => setTimeout(resolve, 5));

  // One that isn't referenced doesn't keep the program running.
  (await bound('udp4', '127.0.0.1')).unref();
  server.close(() => console.log('closed'));
  client.close();
  attempt('after closing', () => client.send('a', port));
  attempt('after closing', () => client.address());
}
