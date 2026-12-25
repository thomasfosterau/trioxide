// `lookup` and `lookupService` of `node:dns`, by the system's resolver.

import { checkName, checkOneOf, lookupError } from 'internal/dns/errors';
import {
  checkBoolean,
  checkFunction,
  checkNumber,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  received,
} from 'internal/errors';
import { get_addresses, get_name } from 'native:dns';
import { ip_version } from 'native:tcp';

const isLinux = process.platform === 'linux';
export const ADDRCONFIG = isLinux ? 32 : 1024;
export const ALL = isLinux ? 16 : 256;
export const V4MAPPED = isLinux ? 8 : 2048;

const FAMILIES = [0, 4, 6];
const ORDERS = ['verbatim', 'ipv4first', 'ipv6first'];
let defaultOrder = 'verbatim';

export const getDefaultResultOrder = () => defaultOrder;
export function setDefaultResultOrder(order) {
  checkOneOf(order, 'dnsOrder', ORDERS);
  defaultOrder = order;
}

let hasWarned = false;
function warn(hostname) {
  if (hasWarned) return;
  hasWarned = true;
  process.emitWarning(
    `The provided hostname "${hostname}" is not a valid hostname, and is supported in the dns module solely for compatibility.`,
    'DeprecationWarning',
    'DEP0118',
  );
}

function readOptions(options, hasNames) {
  const own = { family: 0, hints: 0, all: false, order: defaultOrder };
  if (typeof options === 'number') {
    checkOneOf(options, 'family', FAMILIES);
    own.family = options;
    return own;
  }
  if (options !== undefined && typeof options !== 'object') {
    throw invalidArgumentType('options', 'one of type integer or object', options);
  }
  const { all, family, hints, order, verbatim } = options ?? {};
  if (hints != null) {
    checkNumber(hints, 'options.hints');
    own.hints = hints >>> 0;
    if ((own.hints & ~(ADDRCONFIG | ALL | V4MAPPED)) !== 0) throw invalidArgumentValue('hints', own.hints);
  }
  if (family != null) {
    if (hasNames && family === 'IPv4') own.family = 4;
    else if (hasNames && family === 'IPv6') own.family = 6;
    else {
      checkOneOf(family, 'options.family', FAMILIES);
      own.family = family;
    }
  }
  if (all != null) {
    checkBoolean(all, 'options.all');
    own.all = all;
  }
  if (verbatim != null) {
    checkBoolean(verbatim, 'options.verbatim');
    own.order = verbatim ? 'verbatim' : 'ipv4first';
  }
  if (order != null) {
    checkOneOf(order, 'options.order', ORDERS);
    own.order = order;
  }
  return own;
}

/** Calls `done` with an error, or with `null` and a list of addresses with their families. */
function find(hostname, { family, hints, order }, done) {
  if (!hostname) {
    warn(hostname);
    process.nextTick(done, null, []);
    return;
  }
  const version = ip_version(hostname);
  if (version) {
    process.nextTick(done, null, [{ address: hostname, family: version }]);
    return;
  }
  const first = { verbatim: 0, ipv4first: 4, ipv6first: 6 }[order];
  get_addresses(hostname, family, hints, first, ([addresses, code, errno]) => {
    if (addresses === undefined) done(lookupError(code, errno, 'getaddrinfo', hostname));
    else done(null, addresses.map((address) => ({ address, family: family || ip_version(address) })));
  });
}

export function lookup(hostname, options, callback) {
  if (hostname) checkName(hostname, 'hostname');
  if (typeof options === 'function') {
    callback = options;
    options = undefined;
  } else checkFunction(arguments.length === 2 && typeof options !== 'object' ? options : callback, 'callback');
  const own = readOptions(options, true);
  find(hostname, own, (error, found) => {
    if (error) callback(error);
    else if (own.all) callback(null, found);
    else callback(null, found[0]?.address ?? null, found[0]?.family ?? (own.family === 6 ? 6 : 4));
  });
  return {};
}

export function promiseLookup(hostname, options) {
  if (hostname) checkName(hostname, 'hostname');
  const own = readOptions(options, false);
  return new Promise((resolve, reject) => {
    find(hostname, own, (error, found) => {
      if (error) reject(error);
      else if (own.all) resolve(found);
      else resolve(found[0] ?? { address: null, family: own.family === 6 ? 6 : 4 });
    });
  });
}

function checkService(count, given, names) {
  if (given < count) {
    const shown = names.map((name) => `"${name}"`);
    const list = `${shown.slice(0, -1).join(', ')}${count > 2 ? ',' : ''} and ${shown.at(-1)}`;
    throw codedError(TypeError, 'ERR_MISSING_ARGS', `The ${list} arguments must be specified`);
  }
}

function checkAddress(address, port) {
  if (!ip_version(`${address}`)) throw invalidArgumentValue('address', address);
  const isNumber = typeof port === 'number' || (typeof port === 'string' && port.trim() !== '');
  if (!isNumber || +port !== +port >>> 0 || port > 0xffff) {
    const text = `Port should be >= 0 and < 65536.${received(port)}.`;
    throw codedError(RangeError, 'ERR_SOCKET_BAD_PORT', text);
  }
}

function findService(address, port, done) {
  get_name(address, +port, ([hostname, service, errno]) => {
    if (hostname === undefined) done(lookupError(service, errno, 'getnameinfo', address));
    else done(null, hostname, service);
  });
}

export function lookupService(address, port, callback) {
  checkService(3, arguments.length, ['address', 'port', 'callback']);
  checkAddress(address, port);
  checkFunction(callback, 'callback');
  findService(address, port, callback);
  return {};
}

export function promiseLookupService(address, port) {
  checkService(2, arguments.length, ['address', 'port']);
  checkAddress(address, port);
  return new Promise((resolve, reject) => {
    findService(address, port, (error, hostname, service) => {
      if (error) reject(error);
      else resolve({ hostname, service });
    });
  });
}
