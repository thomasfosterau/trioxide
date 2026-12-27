import { createSocket } from 'node:dgram';
import dns, { Resolver } from 'node:dns';
import promises from 'node:dns/promises';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { domainToASCII, domainToUnicode } from 'node:url';
import { promisify } from 'node:util';

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

const describe = ({ errno, code, syscall, hostname, message }: any) => ({ errno, code, syscall, hostname, message });

/** Calls something with a callback, and prints what that gets. */
const call = (name: string, run: (callback: (...given: any[]) => void) => unknown) =>
  new Promise<void>((resolve) => {
    run((error, ...rest) => {
      console.log(name, error ? describe(error) : error, ...rest);
      resolve();
    });
  });

const encoded = (name: string) =>
  Buffer.concat([...name.split('.').flatMap((label) => [Buffer.from([label.length]), Buffer.from(label)]), Buffer.of(0)]);
const short = (...values: number[]) => Buffer.from(values.flatMap((value) => [value >> 8, value & 255]));
const long = (...values: number[]) => Buffer.concat(values.map((value) => short(value >>> 16, value & 0xffff)));
const text = (...values: string[]) =>
  Buffer.concat(values.flatMap((value) => [Buffer.from([value.length]), Buffer.from(value)]));

/** What the server knows: the type and data of each record. */
const RECORDS: Record<string, [number, Buffer][]> = {
  'a.test': [
    [1, Buffer.of(10, 0, 0, 1)],
    [1, Buffer.of(10, 0, 0, 2)],
    [28, Buffer.from('20010db8000000000000000000000001', 'hex')],
    [15, Buffer.concat([short(10), encoded('mail.test')])],
    [16, text('one', 'two')],
    [16, text('ü'.normalize('NFD').length > 1 ? 'three' : 'four')],
    [2, encoded('ns1.test')],
    [6, Buffer.concat([encoded('ns1.test'), encoded('admin.test'), long(1, 2, 3, 4, 5)])],
    [257, Buffer.concat([Buffer.of(128), text('issue'), Buffer.from('ca.test')])],
  ],
  '_sip._tcp.a.test': [[33, Buffer.concat([short(1, 2, 5060), encoded('sip.test')])]],
  '_443._tcp.a.test': [[52, Buffer.from([3, 1, 1, 9, 8, 7])]],
  'naptr.test': [[35, Buffer.concat([short(100, 10), text('u', 'E2U+sip', '!^.*$!sip:a@b!'), encoded('to.test')])]],
  'alias.test': [
    // Its target is where the question has the name, two labels in.
    [5, Buffer.concat([text('real'), short(0xc000 | 18)])],
    [1, Buffer.of(10, 0, 0, 3)],
  ],
  '4.3.2.1.in-addr.arpa': [[12, encoded('host.test')], [12, encoded('other.test')]],
  '1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6.arpa': [[12, encoded('six.test')]],
  'large.test': Array.from({ length: 60 }, (_, index) => [16, text(`${index}`.padStart(40, '.'))]),
  'xn--bcher-kva.test': [[1, Buffer.of(10, 0, 0, 4)]],
};
const CODES: Record<string, number> = { 'format.test': 1, 'broken.test': 2, 'unknown.test': 4, 'refused.test': 5 };

function answer(question: Buffer, isPacket: boolean) {
  let at = 12;
  const labels = [];
  while (question[at] !== 0) {
    labels.push(question.toString('latin1', at + 1, at + 1 + question[at]));
    at += question[at] + 1;
  }
  const name = labels.join('.').toLowerCase();
  const type = question.readUInt16BE(at + 1);
  const end = at + 5;
  const known = RECORDS[name];
  const code = CODES[name] ?? (known === undefined && name !== 'empty.test' ? 3 : 0);
  const records = (known ?? []).filter(([own]) => type === 255 || own === type || own === 5);
  const isCut = isPacket && records.length > 20;
  const parts = [question.subarray(0, 2), Buffer.of(0x81 | (isCut ? 2 : 0), 0x80 | code)];
  parts.push(short(1, isCut ? 0 : records.length, 0, 0), question.subarray(12, end));
  if (!isCut) {
    for (const [own, data] of records) parts.push(short(0xc00c, own, 1), long(300), short(data.length), data);
  }
  return Buffer.concat(parts);
}

export async function main() {
  // The system's own resolver, which has the names of this computer.
  await call('lookup', (done) => dns.lookup('localhost', 4, done));
  await call('lookup all', (done) => dns.lookup('localhost', { all: true, family: 4 }, done));
  await call('lookup by name', (done) => dns.lookup('localhost', { family: 'IPv4', hints: dns.ADDRCONFIG }, done));
  await call('lookup of an address', (done) => dns.lookup('::1', done));
  await call('lookup of an address', (done) => dns.lookup('10.1.2.3', { all: true }, done));
  await call('lookup of nothing', (done) => dns.lookup('missing.invalid', done));
  await call('lookupService', (done) => dns.lookupService('127.0.0.1', 80, (error, _, service) => done(error, service)));
  console.log(await promises.lookup('localhost', 4), await promises.lookup('127.0.0.1', { all: true }));
  console.log(await promisify(dns.lookup)('localhost', 4));
  await promises.lookup('missing.invalid').catch((error) => console.log(describe(error)));
  console.log((await promises.lookupService('127.0.0.1', 80)).service);

  const server = createSocket('udp4');
  server.on('message', (question, from) => {
    if (!question.includes('silent')) server.send(answer(question, true), from.port, from.address);
  });
  server.bind(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  const stream = createServer((socket) => {
    socket.on('data', (data) => {
      const own = answer(data.subarray(2), false);
      socket.end(Buffer.concat([short(own.length), own]));
    });
  });
  stream.listen(port, '127.0.0.1');
  await once(stream, 'listening');

  const resolver = new Resolver({ timeout: 100, tries: 2 });
  resolver.setServers([`127.0.0.1:${port}`]);
  console.log(resolver.getServers().length, resolver.getServers()[0] === `127.0.0.1:${port}`);
  await call('A', (done) => resolver.resolve4('a.test', done));
  await call('A with times', (done) => resolver.resolve4('A.test', { ttl: true }, done));
  await call('AAAA', (done) => resolver.resolve6('a.test', done));
  await call('MX with times', (done) => (resolver as any).resolveMx('a.test', { ttl: true }, done));
  await call('by default', (done) => resolver.resolve('a.test', done));
  for (const type of ['MX', 'TXT', 'NS', 'SOA', 'CAA', 'ANY']) {
    await call(type, (done) => resolver.resolve('a.test', type, done));
  }
  await call('SRV', (done) => resolver.resolveSrv('_sip._tcp.a.test', done));
  await call('TLSA', (done) => (resolver as any).resolveTlsa('_443._tcp.a.test', done));
  await call('NAPTR', (done) => resolver.resolveNaptr('naptr.test', done));
  await call('CNAME', (done) => resolver.resolveCname('alias.test', done));
  await call('A of an alias', (done) => resolver.resolve4('alias.test', done));
  await call('PTR', (done) => resolver.resolvePtr('4.3.2.1.in-addr.arpa', done));
  await call('reverse', (done) => resolver.reverse('1.2.3.4', done));
  await call('reverse', (done) => resolver.reverse('2001:db8::1', done));
  await call('international', (done) => resolver.resolve4('bücher.test', done));
  await call('over TCP', (done) => resolver.resolveTxt('large.test', (error, found) => done(error, found.length, found[59])));
  for (const name of ['missing.test', 'empty.test', 'format.test', 'broken.test', 'unknown.test', 'refused.test', 'silent.test']) {
    await call(name, (done) => resolver.resolve4(name, done));
  }
  await call('a bad name', (done) => resolver.resolve4(`${'a'.repeat(64)}.test`, done));

  const asking = call('cancelled', (done) => resolver.resolve4('silent.test', done));
  attempt('servers while asking', () => resolver.setServers(['127.0.0.1']));
  resolver.cancel();
  await asking;

  const own = new promises.Resolver({ timeout: 100, tries: 1 });
  own.setServers([`127.0.0.1:${port}`]);
  console.log(await own.resolve4('a.test'), await own.resolveMx('a.test'), await own.resolve('a.test', 'TXT'));
  await own.resolve4('missing.test').catch((error) => console.log(describe(error)));
  dns.setServers([`127.0.0.1:${port}`]);
  console.log(await promises.resolve4('a.test'), await promisify(dns.resolve6)('a.test'));
  await call('shared', (done) => dns.resolveNs('a.test', done));

  // Classes that extend them, and what the functions look like.
  class Own extends Resolver {
    constructor() {
      super({ tries: 1, timeout: 50 });
    }
  }
  const extended = new Own();
  extended.setServers([`127.0.0.1:${port}`]);
  console.log(extended instanceof Resolver, Object.getPrototypeOf(Resolver).name, Resolver.length, promises.Resolver.name);
  await call('extended', (done) => extended.resolve4('a.test', done));
  await call('by name', (done) => dns.resolve('a.test', 'MX', done));
  console.log(Object.keys(Resolver.prototype).join(' '), Object.keys(promises.Resolver.prototype).join(' '));
  for (const own of [dns, promises] as any[]) {
    const functions = Object.keys(own).filter((name) => typeof own[name] === 'function' && name !== 'Resolver');
    console.log(functions.map((name) => `${name}: ${own[name].name} ${own[name].length}`).join('\n'));
  }
  console.log(await promisify(dns.lookupService)('127.0.0.1', 80).then((found: any) => Object.keys(found)));
  let isLater = false;
  const stopped = call('cancelled later', (done) =>
    extended.resolve4('silent.test', (error) => done(error, isLater)),
  );
  extended.cancel();
  isLater = true;
  await stopped;
  await promises.reverse('a.test').catch((error) => console.log(describe(error)));

  // Servers and other options.
  resolver.setServers(['127.0.0.1:53', '2001:DB8::A']);
  console.log(resolver.getServers());
  attempt('no such servers', () => resolver.setServers(['1.1.1.1:x']));
  attempt('no such servers', () => resolver.setServers([5 as any]));
  attempt('local address', () => resolver.setLocalAddress('127.0.0.1', '::1'));
  attempt('local address', () => resolver.setLocalAddress('a'));
  attempt('local address', () => resolver.setLocalAddress('127.0.0.1', '127.0.0.2'));
  attempt('largest timeout', () => new Resolver({ maxTimeout: -1 } as any));
  attempt('without new', () => (Resolver as any)());
  attempt('lookup options', () => dns.lookup('a', 'b' as any, () => {}));
  attempt('lookup family', () => dns.lookup('a', 5, () => {}));
  attempt('lookup order', () => dns.lookup('a', { order: 'other' as any }, () => {}));
  attempt('lookup all', () => dns.lookup('a', { all: 1 } as any, () => {}));
  attempt('lookup with promises', () => promises.lookup('a', { family: 'IPv4' } as any));
  attempt('missing', () => (promises as any).lookupService('127.0.0.1'));
  attempt('null byte', () => dns.lookup('a\0b', () => {}));
  resolver.setServers(['1.1.1.1', '[2001:db8::1]:53', '2001:db8::2', '[2001:db8::3]:5353', '8.8.8.8:5353']);
  console.log(resolver.getServers());
  attempt('servers', () => resolver.setServers(['a.test']));
  attempt('servers', () => resolver.setServers('1.1.1.1' as any));
  attempt('timeout', () => new Resolver({ timeout: 1.5 }));
  attempt('tries', () => new Resolver({ tries: 0 }));
  attempt('type', () => resolver.resolve('a.test', 'B' as any, () => {}));
  attempt('name', () => resolver.resolve4(5 as any, () => {}));
  attempt('callback', () => resolver.resolve4('a.test', undefined as any));
  attempt('reverse', () => resolver.reverse('a.test', () => {}));
  attempt('lookup name', () => dns.lookup(5 as any, () => {}));
  attempt('lookup callback', () => dns.lookup('a', {} as any));
  attempt('lookup family', () => dns.lookup('a', { family: 5 }, () => {}));
  attempt('lookup hints', () => dns.lookup('a', { hints: 1 }, () => {}));
  attempt('lookupService', () => (dns as any).lookupService('127.0.0.1', 80));
  attempt('lookupService', () => dns.lookupService('a', 80, () => {}));
  attempt('lookupService', () => dns.lookupService('127.0.0.1', 80_000, () => {}));
  console.log(dns.getDefaultResultOrder());
  dns.setDefaultResultOrder('ipv4first');
  console.log(promises.getDefaultResultOrder());
  attempt('order', () => dns.setDefaultResultOrder('other' as any));
  console.log(dns.NOTFOUND, dns.CANCELLED, promises.TIMEOUT, dns.promises === promises);
  console.log(Object.keys(dns).sort().join(' '));
  console.log(Object.keys(promises).sort().join(' '));

  console.log(domainToASCII('español.com'), domainToASCII('xn--iñvalid.com'), domainToUnicode('xn--fiq228c.com'));
  server.close();
  stream.close();
}
