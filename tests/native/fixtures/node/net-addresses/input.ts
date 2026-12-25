// `net.SocketAddress` and `net.BlockList`, also of sockets and servers.

import { EventEmitterAsyncResource } from 'node:events';
import { AsyncLocalStorage } from 'node:async_hooks';
import net, { BlockList, SocketAddress } from 'node:net';
import type { AddressInfo } from 'node:net';
import { once } from 'node:events';

function show(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

function addresses(): void {
  show('default', () => new SocketAddress());
  show('v6', () => new SocketAddress({ family: 'ipv6', address: '2001:0db8:0:0:0:0:0:1', port: 80, flowlabel: 7 }));
  show('mapped', () => new SocketAddress({ family: 'ipv6', address: '::FFFF:1.2.3.4' }).address);
  show('invalid', () => new SocketAddress({ address: '1.2.3' }));
  show('port', () => new SocketAddress({ port: 70_000 }));
  show('family', () => new SocketAddress({ family: 'ipx' as 'ipv4' }));
  const parse = (SocketAddress as unknown as { parse(text: string): SocketAddress | undefined }).parse;
  for (const text of ['1.2.3.4:80', '[::1]:5', 'localhost', ':']) show(text, () => parse(text));
}

function lists(): BlockList {
  const list = new BlockList();
  list.addAddress('123.123.123.123');
  list.addRange('10.0.0.1', '10.0.0.10');
  list.addSubnet('8592:757c:efae:4e45::', 64, 'ipv6');
  console.log(list);
  for (const [address, family] of [
    ['123.123.123.123', 'ipv4'],
    ['10.0.0.3', 'ipv4'],
    ['10.0.0.11', 'ipv4'],
    ['::ffff:7b7b:7b7b', 'ipv6'],
    ['8592:757c:efae:4e45:fb5d:d62a:0d00:8e17', 'ipv6'],
    ['nothing', 'ipv4'],
  ] as const) {
    show(address, () => list.check(address, family));
  }
  show('order', () => list.addRange('10.0.0.2', '10.0.0.1'));
  show('prefix', () => list.addSubnet('10.0.0.0', 33));
  show('json', () => {
    const copy = new BlockList() as BlockList & { fromJSON(data: string): void };
    copy.fromJSON(JSON.stringify(list));
    return [copy.rules, BlockList.isBlockList(copy), BlockList.isBlockList({})];
  });
  return list;
}

async function sockets(): Promise<void> {
  const blockList = new BlockList();
  blockList.addAddress('127.0.0.1');
  const blocking = net.createServer({ blockList }, () => console.log('never'));
  blocking.listen(0, '127.0.0.1');
  await once(blocking, 'listening');
  const { port } = blocking.address() as AddressInfo;
  const refused = net.connect(port, '127.0.0.1');
  refused.on('error', () => {});
  await once(refused, 'close');
  console.log('closed by the server');

  const own = net.connect({ port, host: '127.0.0.1', blockList });
  const [error] = (await once(own, 'error').catch((reason) => [reason])) as [NodeJS.ErrnoException];
  console.log(error.code, error.message);
  show('option', () => new net.Socket({ blockList: {} } as net.SocketConstructorOpts));
  blocking.close();
  net.setDefaultAutoSelectFamily(false);
  net.setDefaultAutoSelectFamilyAttemptTimeout(3);
  console.log(net.getDefaultAutoSelectFamily(), net.getDefaultAutoSelectFamilyAttemptTimeout());
}

function emitters(): void {
  const storage = new AsyncLocalStorage<string>();
  class Own extends EventEmitterAsyncResource {}
  const emitter = storage.run('made here', () => new EventEmitterAsyncResource({ name: 'Q' }));
  const own = storage.run('and here', () => new Own());
  for (const it of [emitter, own]) {
    it.on('go', function (this: unknown, value: number) {
      console.log(storage.getStore(), value, this === it);
    });
    storage.run('elsewhere', () => it.emit('go', 1));
    console.log(typeof it.asyncId, it.asyncResource.eventEmitter === it);
    it.emitDestroy();
  }
  show('name', () => new EventEmitterAsyncResource());
}

export async function main(): Promise<void> {
  addresses();
  lists();
  emitters();
  await sockets();
}
