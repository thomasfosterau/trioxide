// How a socket of node:net gets its connection: it finds the addresses of a host and tries them.

import {
  checkBoolean, checkFunction, checkInteger, checkNumber, codedError, systemError,
} from 'internal/errors';
import { provided } from 'internal/optional';
import { cancel, close, connect, connect_to, ip_version, lookup as findAddresses } from 'native:tcp';

/** Of a socket: the native attempt under way, as `{ id, timer }` */
const kAttempt = Symbol('kAttempt');
const ADDRCONFIG = process.platform === 'linux' ? 32 : 1024;
const LEAST_ATTEMPT_TIMEOUT = 10;

/** What sockets do that don't say. */
export const defaults = { selectsFamily: true, attemptTimeout: 250 };

export function checkAttemptTimeout(value, name) {
  checkInteger(value, name, 1, 0x7fff_ffff);
  return Math.max(value, LEAST_ATTEMPT_TIMEOUT);
}

const versionOf = (ip) => (typeof ip === 'string' ? ip_version(ip) : 0);

const invalidIp = (ip) => codedError(TypeError, 'ERR_INVALID_IP_ADDRESS', `Invalid IP address: ${ip}`);

function invalidFamily(family, { host, port }) {
  const error = codedError(
    RangeError,
    'ERR_INVALID_ADDRESS_FAMILY',
    `Invalid address family: ${family} ${host}:${port}`,
  );
  return Object.assign(error, { host, port });
}

function aggregate(errors) {
  return Object.assign(new AggregateError(errors), { code: errors[0].code });
}

/** Stops the attempt to connect of a socket that is destroyed. */
export function stopConnecting(socket) {
  const attempt = socket[kAttempt];
  if (attempt === undefined) return;
  socket[kAttempt] = undefined;
  clearTimeout(attempt.timer);
  cancel(attempt.id);
}

/**
 * What to call when an attempt is over, unless the socket was destroyed since or tries another. `idOf`
 * gives the attempt's number, which comes only once it has begun.
 */
const whenOver = (socket, idOf, callback) => (failure, handle) => {
  if (socket[kAttempt]?.id === idOf()) {
    stopConnecting(socket);
    callback(failure, handle);
  } else if (handle !== undefined) {
    close(handle);
  }
};

/** Tries one address after the other. The last ones have as long as they need. */
class Attempts {
  constructor(socket, { port, localAddress, localPort }, established) {
    Object.assign(this, { socket, port, localAddress, localPort, established });
    this.addresses = [];
    this.errors = [];
    this.timeout = undefined;
  }

  try(addresses) {
    this.addresses = addresses;
    this.next();
  }

  next() {
    const { addresses, errors, socket } = this;
    if (addresses.length === 0) {
      socket.destroy(errors.length === 1 ? errors[0] : aggregate(errors));
      return;
    }
    const [address] = addresses;
    this.addresses = addresses.slice(1);
    const family = ip_version(address);
    const isBlocked = socket.blockList?.check(address, `ipv${family}`);
    if (isBlocked) {
      const error = codedError(Error, 'ERR_IP_BLOCKED', `IP(${address}) is blocked by net.BlockList`);
      errors.push(error);
      if (this.timeout !== undefined) socket.emit('connectionAttemptFailed', address, this.port, family, error);
      this.next();
      return;
    }
    this.begin(address, family);
  }

  begin(address, family) {
    const { port, socket } = this;
    const isSeveral = this.timeout !== undefined;
    const from = this.localAddress ?? (this.localPort ? (family === 4 ? '0.0.0.0' : '::') : undefined);
    const fail = (error) => {
      if (!isSeveral || error.syscall === 'connect') socket.emit('connectionAttemptFailed', address, port, family, error);
      this.errors.push(error);
      this.next();
    };
    const startTime = performance.now();
    const onDone = whenOver(socket, () => id, (failure, handle) => {
      if (failure === undefined) this.established(handle, address, startTime);
      else fail(this.failure(failure, address));
    });
    const id = connect(address, port, onDone, from, this.localPort);
    if (Array.isArray(id)) {
      const error = systemError(id, 'bind', from, this.localPort);
      if (isSeveral) fail(error);
      else process.nextTick(() => socket.destroy(error));
      return;
    }
    if (isSeveral) socket.autoSelectFamilyAttemptedAddresses.push(`${address}:${port}`);
    const attempt = { id, timer: undefined };
    socket[kAttempt] = attempt;
    socket.emit('connectionAttempt', address, port, family);
    if (!isSeveral || this.addresses.length === 0 || socket[kAttempt] !== attempt) return;
    attempt.timer = setTimeout(() => {
      stopConnecting(socket);
      socket.emit('connectionAttemptTimeout', address, port, family);
      this.errors.push(this.failure(['ETIMEDOUT', -110], address));
      if (socket.connecting) this.next();
    }, this.timeout);
  }

  failure(reason, address) {
    const { localAddress, localPort } = this;
    const error = systemError(reason, 'connect', address, this.port);
    if (localAddress && localPort) {
      error.message += ` - Local (${localAddress}:${localPort})`;
      Object.assign(error, { localAddress, localPort });
    }
    return error;
  }
}

/** The addresses to try, of each family in turn. */
function inTurn(found) {
  const families = new Map();
  for (const { address, family } of found) {
    if (versionOf(address) === 0 || (family !== 4 && family !== 6)) continue;
    if (!families.has(family)) families.set(family, new Set());
    families.get(family).add(address);
  }
  const [first = [], second = []] = [...families.values()].map((own) => [...own]);
  const list = [];
  for (let i = 0; i < Math.max(first.length, second.length); i++) {
    if (i < first.length) list.push(first[i]);
    if (i < second.length) list.push(second[i]);
  }
  return list;
}

/** Finds a host as `dns.lookup` does. */
function lookupHost(host, { family, all }, callback) {
  findAddresses(host, (addresses) => {
    const found = (addresses ?? [])
      .map((address) => ({ address, family: ip_version(address) }))
      .filter((own) => !family || own.family === family);
    if (found.length === 0) {
      const error = systemError(['ENOTFOUND', -3008], 'getaddrinfo');
      error.message += ` ${host}`;
      error.hostname = host;
      callback(error);
    } else if (all) callback(null, found);
    else callback(null, found[0].address, found[0].family);
  });
}

function familyOf(family) {
  if (family === 'IPv4') return 4;
  if (family === 'IPv6') return 6;
  return family;
}

/** Connects a socket to a port of a host. `established` takes the native handle. */
export function connectTo(socket, host, options, established) {
  const { autoSelectFamily, autoSelectFamilyAttemptTimeout, localAddress, localPort, lookup } = options;
  if (localAddress && versionOf(localAddress) === 0) throw invalidIp(localAddress);
  if (localPort) checkNumber(localPort, 'options.localPort');
  if (autoSelectFamily != null) checkBoolean(autoSelectFamily, 'options.autoSelectFamily');
  const timeout = autoSelectFamilyAttemptTimeout == null
    ? defaults.attemptTimeout
    : checkAttemptTimeout(autoSelectFamilyAttemptTimeout, 'options.autoSelectFamilyAttemptTimeout');
  const attempts = new Attempts(socket, options, established);
  if (ip_version(host)) {
    process.nextTick(() => {
      if (socket.connecting) attempts.try([host]);
    });
    return;
  }
  if (lookup != null) checkFunction(lookup, 'options.lookup');
  socket._host = host;
  const family = familyOf(options.family);
  const isFixed = family === 4 || family === 6;
  const query = { family, hints: options.hints || 0 };
  if (process.platform !== 'win32' && !isFixed && query.hints === 0) query.hints = ADDRCONFIG;
  const find = lookup || lookupHost;
  const fail = (error) => process.nextTick(() => socket.destroy(error));

  if (!isFixed && !localAddress && (autoSelectFamily ?? defaults.selectsFamily)) {
    query.all = true;
    find(host, query, (error, addresses) => {
      if (!socket.connecting) return;
      if (error) {
        socket.emit('lookup', error, undefined, undefined, host);
        fail(error);
        return;
      }
      for (const own of addresses) {
        socket.emit('lookup', error, own.address, own.family, host);
        if (!socket.connecting) return;
      }
      const list = inTurn(addresses);
      if (list.length === 0) {
        const [first] = addresses;
        fail(versionOf(first.address) === 0 ? invalidIp(first.address) : invalidFamily(first.family, options));
        return;
      }
      if (list.length > 1) {
        socket.autoSelectFamilyAttemptedAddresses = [];
        attempts.timeout = timeout;
      }
      attempts.try(list);
    });
    return;
  }
  find(host, query, (error, address, own) => {
    socket.emit('lookup', error, address, own, host);
    if (!socket.connecting) return;
    if (error) fail(error);
    else if (versionOf(address) === 0) fail(invalidIp(address));
    else if (own !== 4 && own !== 6) fail(invalidFamily(own, options));
    else attempts.try([address]);
  });
}

/** Connects a socket to a Unix socket. */
export function connectToPath(socket, path, established) {
  const startTime = performance.now();
  const onDone = whenOver(socket, () => id, (failure, handle) => {
    if (failure === undefined) {
      established(handle, path, startTime);
      return;
    }
    const error = systemError(failure, 'connect', path);
    socket.emit('connectionAttemptFailed', path, undefined, undefined, error);
    socket.destroy(error);
  });
  const id = connect_to(path, onDone);
  socket[kAttempt] = { id, timer: undefined };
}

/** Tells `node:perf_hooks` of a connection, if something observes that. */
export function observe(startTime, host, port) {
  const timeline = provided('timeline');
  if (timeline?.isObserved('net')) timeline.finish('connect', 'net', startTime, { host, port });
}
