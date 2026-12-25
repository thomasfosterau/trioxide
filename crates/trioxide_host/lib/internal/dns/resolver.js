// The `Resolver` classes of `node:dns`, which ask name servers themselves.

import { CODES, checkName, lookupError } from 'internal/dns/errors';
import { checkFunction, checkInteger, checkString, codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { cancel, hosts, query, servers as systemServers } from 'native:dns';
import { ip_version } from 'native:tcp';
import { parse } from 'native:url';
import { inspect } from 'native:util';

const PORT = 53;

/** The types: what Node calls a query for one, the number, and what a record looks like. */
const TYPES = {
  __proto__: null,
  ANY: ['queryAny', 255],
  A: ['queryA', 1, (address) => address],
  AAAA: ['queryAaaa', 28, (address) => address],
  CAA: ['queryCaa', 257, (critical, tag, value) => ({ critical, [tag]: value })],
  CNAME: ['queryCname', 5, (value) => value],
  MX: ['queryMx', 15, (priority, exchange) => ({ exchange, priority })],
  NS: ['queryNs', 2, (value) => value],
  TLSA: [
    'queryTlsa',
    52,
    (certUsage, selector, match, { buffer, byteOffset, byteLength }) => ({
      certUsage,
      selector,
      match,
      data: buffer.slice(byteOffset, byteOffset + byteLength),
    }),
  ],
  TXT: ['queryTxt', 16, (...entries) => entries],
  SRV: ['querySrv', 33, (priority, weight, port, name) => ({ name, port, priority, weight })],
  PTR: ['queryPtr', 12, (value) => value],
  NAPTR: [
    'queryNaptr',
    35,
    (order, preference, flags, service, regexp, replacement) => ({
      flags,
      service,
      regexp,
      replacement,
      order,
      preference,
    }),
  ],
  SOA: [
    'querySoa',
    6,
    (nsname, hostmaster, serial, refresh, retry, expire, minttl) => ({
      nsname,
      hostmaster,
      serial,
      refresh,
      retry,
      expire,
      minttl,
    }),
  ],
};
const NAMES = Object.fromEntries(Object.entries(TYPES).map(([name, [, number]]) => [number, name]));

/** The order of the types in what `resolveAny` finds. */
const ORDER = [1, 5, 28, 15, 2, 16, 33, 12, 35, 6, 52, 257];

/** A record as `resolveAny` has it, which says its type. */
function describe([number, ttl, ...parts]) {
  const type = NAMES[number];
  const own = TYPES[type][2](...parts);
  if (type === 'A' || type === 'AAAA') return { address: own, ttl, type };
  if (type === 'TXT') return { entries: own, type };
  return typeof own === 'string' ? { value: own, type } : { ...own, type };
}

/** The name that has the names of an address. */
function reverseName(ip) {
  if (ip_version(ip) === 4) return `${ip.split('.').reverse().join('.')}.in-addr.arpa`;
  const [head, tail] = new URL(`http://[${ip}]`).hostname.slice(1, -1).split('::');
  const groups = (text) => (text ? text.split(':') : []);
  const after = groups(tail);
  const before = groups(head);
  const zeros = tail === undefined ? [] : Array(8 - before.length - after.length).fill('0');
  const digits = [...before, ...zeros, ...after].map((group) => group.padStart(4, '0')).join('');
  return `${[...digits].reverse().join('.')}.ip6.arpa`;
}

const kServers = Symbol('kServers');
const kPending = Symbol('kPending');
const kOptions = Symbol('kOptions');
const kLocal = Symbol('kLocal');

function readServer(server, index) {
  checkString(server, `servers[${index}]`);
  if (ip_version(server)) return [server, PORT];
  const match = /^\[([^[\]]*)\]/.exec(server);
  const [, host, port] = /(^.+?)(?::(\d+))?$/.exec(server) ?? [];
  if (match && ip_version(match[1])) return [match[1], Number(port) || PORT];
  if (host !== undefined && ip_version(host)) return [host, Number(port ?? PORT)];
  throw codedError(TypeError, 'ERR_INVALID_IP_ADDRESS', `Invalid IP address: ${server}`);
}

class ResolverBase {
  constructor(options = undefined) {
    const { maxTimeout = 0, timeout = -1, tries = 4 } = { ...options };
    checkInteger(timeout, 'options.timeout', -1, 2 ** 31 - 1);
    checkInteger(tries, 'options.tries', 1, 2 ** 31 - 1);
    checkInteger(maxTimeout, 'options.maxTimeout', 0, 2 ** 32 - 1);
    const hidden = {
      [kOptions]: { value: { maxTimeout, timeout: timeout < 0 ? 2000 : timeout, tries } },
      [kPending]: { value: new Map() },
      [kServers]: { value: undefined, writable: true },
      [kLocal]: { value: [undefined, undefined], writable: true },
    };
    Object.defineProperties(this, hidden);
  }
  cancel() {
    for (const [id, stop] of [...this[kPending]]) if (cancel(id)) stop();
    this[kPending].clear();
  }
  getServers() {
    this[kServers] ??= systemServers().map((address) => [address, PORT]);
    return this[kServers].map(([address, port]) => {
      if (port === PORT) return address;
      return `${ip_version(address) === 6 ? `[${address}]` : address}:${port}`;
    });
  }
  setServers(servers) {
    if (!Array.isArray(servers)) throw invalidArgumentType('servers', 'an instance of Array', servers);
    const own = servers.map(readServer);
    if (this[kPending].size > 0) {
      const text = `c-ares failed to set servers: "There are pending queries." [${inspect(servers, { depth: 0 })}]`;
      throw codedError(Error, 'ERR_DNS_SET_SERVERS_FAILED', text);
    }
    this[kServers] = own;
  }
  setLocalAddress(ipv4, ipv6) {
    checkName(ipv4, 'ipv4');
    if (ipv6 !== undefined) checkName(ipv6, 'ipv6');
    const local = [undefined, undefined];
    for (const address of [ipv4, ipv6]) {
      if (address === undefined) continue;
      const version = ip_version(address);
      if (!version) throw codedError(Error, 'ERR_INVALID_ARG_VALUE', 'Invalid IP address.');
      const index = version === 4 ? 0 : 1;
      if (local[index] !== undefined) {
        throw codedError(Error, 'ERR_INVALID_ARG_VALUE', `Cannot specify two IPv${version} addresses.`);
      }
      local[index] = address;
    }
    this[kLocal] = local;
  }
}

/** Asks for the records of a type, and calls `done` with an error or `null` and the list. */
function ask(resolver, type, name, done) {
  const isReverse = type === 'reverse';
  const [syscall, number, read] = isReverse ? ['getHostByAddr', 12, (value) => value] : TYPES[type];
  if (isReverse) {
    // A name that isn't an address has none.
    if (!ip_version(name)) return -22;
    const known = hosts(name);
    if (known.length > 0) {
      process.nextTick(done, null, known.slice(1), []);
      return 0;
    }
  }
  resolver.getServers();
  const { maxTimeout, timeout, tries } = resolver[kOptions];
  const fail = (code) => done(lookupError(code, undefined, syscall, name));
  let id;
  const finish = (records, code) => {
    resolver[kPending].delete(id);
    if (records === undefined) {
      fail(code);
      return;
    }
    if (type === 'ANY') {
      const sorted = records.toSorted((a, b) => ORDER.indexOf(a[0]) - ORDER.indexOf(b[0]));
      done(null, sorted.map(describe), []);
    } else if (type === 'SOA') {
      // A name has only one.
      done(null, read(...records[0].slice(2)), []);
    } else {
      const list = records.map(([, , ...parts]) => read(...parts));
      done(null, list, records.map(([, ttl]) => ttl));
    }
  };
  const asked = isReverse ? reverseName(name) : parse(`ws://${name}`)?.[6] || name;
  const [ipv4, ipv6] = resolver[kLocal];
  id = query(asked, number, resolver[kServers].flat(), timeout, tries, maxTimeout, ipv4, ipv6, finish);
  resolver[kPending].set(id, () => fail(CODES.CANCELLED));
  return 0;
}

const withTimes = (list, ttls) => list.map((address, index) => ({ address, ttl: ttls[index] }));

const invalidAddress = (name) => lookupError('EINVAL', -22, 'getHostByAddr', name);

function callbackForm(type) {
  function own(name, options, callback) {
    if (arguments.length > 2) callback = arguments[2];
    else {
      callback = options;
      options = undefined;
    }
    checkName(name, 'name');
    checkFunction(callback, 'callback');
    const failed = ask(this, type, name, (error, list, ttls) => {
      if (error) callback(error);
      else callback(null, options?.ttl && ttls.length > 0 ? withTimes(list, ttls) : list);
    });
    if (failed) throw invalidAddress(name);
    return {};
  }
  return named(own, type);
}

function promiseForm(type) {
  function own(name, options) {
    checkName(name, 'name');
    return new Promise((resolve, reject) => {
      const failed = ask(this, type, name, (error, list, ttls) => {
        if (error) reject(error);
        else resolve(options?.ttl && ttls.length > 0 ? withTimes(list, ttls) : list);
      });
      if (failed) reject(invalidAddress(name));
    });
  }
  return named(own, type);
}

function named(own, type) {
  const name = type === 'reverse' ? 'getHostByAddr' : TYPES[type][0];
  Object.defineProperty(own, 'name', { value: name, configurable: true });
  return own;
}

const METHODS = {
  resolveAny: 'ANY',
  resolve4: 'A',
  resolve6: 'AAAA',
  resolveCaa: 'CAA',
  resolveCname: 'CNAME',
  resolveMx: 'MX',
  resolveNs: 'NS',
  resolveTlsa: 'TLSA',
  resolveTxt: 'TXT',
  resolveSrv: 'SRV',
  resolvePtr: 'PTR',
  resolveNaptr: 'NAPTR',
  resolveSoa: 'SOA',
  reverse: 'reverse',
};

function resolverClass(form, makeResolve) {
  class Resolver extends ResolverBase {}
  const byType = { __proto__: null };
  for (const [name, type] of Object.entries(METHODS)) {
    Resolver.prototype[name] = form(type);
    byType[type] = Resolver.prototype[name];
  }
  delete byType.reverse;
  Resolver.prototype.resolve = makeResolve((type) => {
    checkString(type, 'rrtype');
    if (byType[type] === undefined) throw invalidArgumentValue('rrtype', type);
    return byType[type];
  });
  return Resolver;
}

export const CallbackResolver = resolverClass(
  callbackForm,
  (find) =>
    function resolve(hostname, rrtype, callback) {
      if (typeof rrtype === 'function') {
        callback = rrtype;
        rrtype = 'A';
      } else if (typeof rrtype !== 'string') throw invalidArgumentType('rrtype', 'of type string', rrtype);
      return find(rrtype).call(this, hostname, callback);
    },
);
export const PromiseResolver = resolverClass(
  promiseForm,
  (find) =>
    function resolve(hostname, rrtype = 'A') {
      return find(rrtype).call(this, hostname);
    },
);

let defaultResolver = new CallbackResolver();
export function setServers(servers) {
  const resolver = new CallbackResolver();
  resolver.setServers(servers);
  defaultResolver = resolver;
}

/** The functions of a class as functions of a module, with the resolver that all share. */
export function sharedFunctions(Resolver) {
  const names = ['getServers', 'resolve', 'resolve4', 'resolve6', 'resolveAny', 'resolveCaa', 'resolveCname'];
  names.push('resolveMx', 'resolveNaptr', 'resolveNs', 'resolvePtr', 'resolveSoa', 'resolveSrv');
  names.push('resolveTlsa', 'resolveTxt', 'reverse');
  const functions = names.map((name) => {
    const method = Resolver.prototype[name];
    const own = (...args) => method.apply(defaultResolver, args);
    Object.defineProperty(own, 'name', { value: `bound ${method.name}`, configurable: true });
    return [name, own];
  });
  return Object.fromEntries(functions);
}
