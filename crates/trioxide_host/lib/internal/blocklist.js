// `SocketAddress` and `BlockList` of node:net.

import {
  checkInteger, checkObject, checkString, codedError, invalidArgumentType, invalidArgumentValue, received,
} from 'internal/errors';
import { provide } from 'internal/optional';
import { ip_version } from 'native:tcp';

const custom = Symbol.for('nodejs.util.inspect.custom');
const MAPPED = 0xffffn << 32n;

const valueOfV4 = (text) => text.split('.').reduce((value, part) => (value << 8n) | BigInt(part), 0n);

const textOfV4 = (value) => [24n, 16n, 8n, 0n].map((shift) => (value >> shift) & 0xffn).join('.');

function valueOfV6(text) {
  // Its last two groups can be an IPv4 address.
  const [, start, v4] = /^(.*:)(\d+\.\d+\.\d+\.\d+)$/.exec(text) ?? [];
  let groups = text;
  if (v4 !== undefined) {
    const value = valueOfV4(v4);
    groups = `${start}${(value >> 16n).toString(16)}:${(value & 0xffffn).toString(16)}`;
  }
  const [before, after] = groups.split('::').map((part) => (part === '' ? [] : part.split(':')));
  const all = after === undefined ? before : [...before, ...Array(8 - before.length - after.length).fill('0'), ...after];
  return all.reduce((value, group) => (value << 16n) | BigInt(`0x${group}`), 0n);
}

/** What `inet_ntop` gives: the first of the longest runs of zeros is left out. */
function textOfV6(value) {
  const groups = [];
  for (let shift = 112n; shift >= 0n; shift -= 16n) groups.push(Number((value >> shift) & 0xffffn));
  let start = -1;
  let length = 1;
  for (let i = 0; i < 8; i++) {
    let end = i;
    while (end < 8 && groups[end] === 0) end++;
    if (end - i > length) [start, length] = [i, end - i];
    if (end > i) i = end;
  }
  const write = (list) => list.map((group) => group.toString(16)).join(':');
  if (start === -1) return write(groups);
  const isV4 = start === 0 && (length === 6 || (length === 5 && groups[5] === 0xffff));
  if (isV4) return `::${length === 5 ? 'ffff:' : ''}${textOfV4(value & 0xffff_ffffn)}`;
  return `${write(groups.slice(0, start))}::${write(groups.slice(start + length))}`;
}

function checkPort(port, name) {
  const isNumber = typeof port === 'number' || (typeof port === 'string' && port.trim() !== '');
  if (isNumber && +port === +port >>> 0 && port <= 0xffff) return port | 0;
  throw codedError(
    RangeError,
    'ERR_SOCKET_BAD_PORT',
    `${name} should be >= 0 and < 65536.${received(port)}.`,
  );
}

let valueOf;

export class SocketAddress {
  #value;
  #isV6;
  #port;
  #flowlabel;

  static {
    valueOf = (address) => ({ value: address.#value, isV6: address.#isV6 });
  }

  static isSocketAddress(value) {
    return value !== null && typeof value === 'object' && #value in value;
  }

  static parse(input) {
    checkString(input, 'input');
    const { hostname, port } = URL.parse(`http://${input}`) ?? {};
    if (hostname === undefined) return undefined;
    const isV6 = hostname.startsWith('[');
    const address = isV6 ? hostname.slice(1, -1) : hostname;
    if (ip_version(address) !== (isV6 ? 6 : 4)) return undefined;
    return new SocketAddress({ address, port: port | 0, family: isV6 ? 'ipv6' : 'ipv4' });
  }

  constructor(options = {}) {
    checkObject(options, 'options');
    const { family: given = 'ipv4' } = options;
    const family = typeof given?.toLowerCase === 'function' ? given.toLowerCase() : given;
    const { address = family === 'ipv4' ? '127.0.0.1' : '::', port = 0, flowlabel = 0 } = options;
    if (family !== 'ipv4' && family !== 'ipv6') throw invalidArgumentValue('options.family', options.family);
    checkString(address, 'options.address');
    this.#port = checkPort(port, 'options.port');
    checkInteger(flowlabel, 'options.flowlabel', 0, 0xffff_ffff);
    this.#flowlabel = flowlabel;
    this.#isV6 = family === 'ipv6';
    if (ip_version(address) !== (this.#isV6 ? 6 : 4)) {
      throw codedError(Error, 'ERR_INVALID_ADDRESS', 'Invalid socket address');
    }
    // Which interface it's of isn't kept.
    this.#value = this.#isV6 ? valueOfV6(address.split('%')[0]) : valueOfV4(address);
  }

  get address() {
    return this.#isV6 ? textOfV6(this.#value) : textOfV4(this.#value);
  }

  get port() {
    return this.#port;
  }

  get family() {
    return this.#isV6 ? 'ipv6' : 'ipv4';
  }

  get flowlabel() {
    return this.#isV6 ? this.#flowlabel : 0;
  }

  toJSON() {
    return { address: this.address, port: this.port, family: this.family, flowlabel: this.flowlabel };
  }

  [custom](depth, options, inspect) {
    if (depth < 0) return '[SocketAddress]';
    const own = { ...options, depth: options.depth == null ? null : options.depth - 1 };
    return `SocketAddress ${inspect(this.toJSON(), own)}`;
  }
}

const isMapped = ({ value, isV6 }) => isV6 && value >> 32n === 0xffffn;

/** The value of an address as an IPv6 one. */
const wide = ({ value, isV6 }) => (isV6 ? value : MAPPED | value);

/** Whether one address can be before another: of two families, only those that IPv6 has of IPv4. */
const isComparable = (a, b) => a.isV6 === b.isV6 || (a.isV6 ? isMapped(a) : isMapped(b));

const isWithin = (address, start, end) =>
  isComparable(address, start) && wide(address) >= wide(start) &&
  isComparable(address, end) && wide(address) <= wide(end);

function isInNetwork(address, network, prefix) {
  if (!network.isV6 && address.isV6 && !isMapped(address)) return false;
  const shift = BigInt((network.isV6 ? 128 : 32) - prefix);
  return wide(address) >> shift === wide(network) >> shift;
}

const labelOf = (address) => `${address.family === 'ipv6' ? 'IPv6' : 'IPv4'} ${address.address}`;

function toAddress(address, family, name) {
  if (SocketAddress.isSocketAddress(address)) return address;
  checkString(address, name);
  checkString(family, 'family');
  return new SocketAddress({ address, family });
}

export class BlockList {
  // The newest is first.
  #rules = [];

  static isBlockList(value) {
    return value !== null && typeof value === 'object' && #rules in value;
  }

  addAddress(address, family = 'ipv4') {
    const own = toAddress(address, family, 'address');
    const only = valueOf(own);
    this.#rules.unshift({
      text: `Address: ${labelOf(own)}`,
      has: (it) => isWithin(it, only, only),
    });
  }

  addRange(start, end, family = 'ipv4') {
    const [first, last] = [toAddress(start, family, 'start'), toAddress(end, family, 'end')];
    const [from, to] = [valueOf(first), valueOf(last)];
    if (isComparable(from, to) && wide(from) > wide(to)) {
      throw invalidArgumentValue('start', first, 'must come before end');
    }
    this.#rules.unshift({
      text: `Range: ${labelOf(first)}-${last.address}`,
      has: (it) => isWithin(it, from, to),
    });
  }

  addSubnet(network, prefix, family = 'ipv4') {
    const own = toAddress(network, family, 'network');
    const isV6 = own.family === 'ipv6';
    checkInteger(prefix, 'prefix', 0, isV6 ? 128 : 32);
    const base = valueOf(own);
    this.#rules.unshift({
      text: `Subnet: ${labelOf(own)}/${prefix}`,
      has: (it) => isInNetwork(it, base, prefix),
    });
  }

  check(address, family = 'ipv4') {
    let own = address;
    if (!SocketAddress.isSocketAddress(address)) {
      checkString(address, 'address');
      checkString(family, 'family');
      if (!/^ipv[46]$/i.test(family) || ip_version(address) !== Number(family[3])) return false;
      own = new SocketAddress({ address, family });
    }
    const value = valueOf(own);
    return this.#rules.some((rule) => rule.has(value));
  }

  get rules() {
    return this.#rules.map(({ text }) => text);
  }

  toJSON() {
    return this.rules;
  }

  fromJSON(data) {
    const list = typeof data === 'string' ? JSON.parse(data) : data;
    if (!Array.isArray(list) || list.some((item) => typeof item !== 'string')) {
      throw invalidArgumentType('data', 'of type string or string[]', list);
    }
    for (const item of list) {
      const [, kind, version, address, last, prefix] =
        /(Address|Range|Subnet): IPv([46]) ([\da-f:.]+)(?:-([\da-f:.]+)|\/(\d{1,3}))?/i.exec(item) ?? [];
      const family = `ipv${version}`;
      if (kind === 'Address') this.addAddress(address, family);
      else if (kind === 'Range' && last !== undefined) this.addRange(address, last, family);
      else if (kind === 'Subnet' && prefix !== undefined) this.addSubnet(address, Number(prefix), family);
    }
  }

  [custom](depth, options, inspect) {
    if (depth < 0) return '[BlockList]';
    const own = { ...options, depth: options.depth == null ? null : options.depth - 1 };
    return `BlockList ${inspect({ rules: this.rules }, own)}`;
  }
}

provide('blocklist', { BlockList, SocketAddress });
