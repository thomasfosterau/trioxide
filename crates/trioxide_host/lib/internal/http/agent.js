// `http.Agent`: the connections of a client, by where they go to.

import { EventEmitter } from 'events';
import { _hasPending, _startReading, kConsume } from 'internal/net';
import { connect, isIP } from 'net';
import { checkString, invalidArgumentType, invalidArgumentValue, outOfRange } from 'internal/errors';
import { inherit } from 'internal/http/messages';

/** What a request that waits for a connection wants. */
const kOptions = Symbol('kOptions');

function onFreeError() {
  this.destroy();
  this.emit('agentRemove');
}

/** What arrives between two requests isn't the response to the next one. */
function guard(socket) {
  if (!(kConsume in socket)) return;
  socket[kConsume] = () => socket.destroy();
  _startReading(socket);
}

/** Over TLS, what arrived can be about the connection itself. */
const hasPending = (socket) =>
  !socket.connecting && !socket.encrypted && kConsume in socket && _hasPending(socket);

function take(sockets, scheduling) {
  return scheduling === 'fifo' ? sockets.shift() : sockets.pop();
}

export function Agent(options) {
  if (!(this instanceof Agent)) return new Agent(options);
  EventEmitter.call(this);
  this.options = { __proto__: null, ...options };
  this.defaultPort = this.options.defaultPort || 80;
  this.protocol = this.options.protocol || 'http:';
  this.options.noDelay ??= true;
  // It's not the path of a socket.
  this.options.path = null;
  this.requests = { __proto__: null };
  this.sockets = { __proto__: null };
  this.freeSockets = { __proto__: null };
  this.keepAliveMsecs = this.options.keepAliveMsecs || 1000;
  this.keepAlive = this.options.keepAlive || false;
  this.maxSockets = this.options.maxSockets || Agent.defaultMaxSockets;
  this.maxFreeSockets = this.options.maxFreeSockets || 256;
  this.scheduling = this.options.scheduling || 'lifo';
  this.maxTotalSockets = this.options.maxTotalSockets;
  this.totalSocketCount = 0;
  const buffer = this.options.agentKeepAliveTimeoutBuffer;
  this.agentKeepAliveTimeoutBuffer = Number.isFinite(buffer) && buffer >= 0 ? buffer : 1000;
  if (this.scheduling !== 'fifo' && this.scheduling !== 'lifo') {
    throw invalidArgumentValue('scheduling', this.scheduling, "must be one of: 'fifo', 'lifo'");
  }
  if (this.maxTotalSockets === undefined) this.maxTotalSockets = Infinity;
  else if (typeof this.maxTotalSockets !== 'number') {
    throw invalidArgumentType('maxTotalSockets', 'of type number', this.maxTotalSockets);
  } else if (!(this.maxTotalSockets >= 1)) throw outOfRange('maxTotalSockets', '>= 1', this.maxTotalSockets);
  this.on('free', (socket, own) => onFree(this, socket, own));
}
Agent.defaultMaxSockets = Infinity;

/** Gives a connection that finished its request to the next one, or keeps it. */
function onFree(agent, socket, options) {
  if (!socket.writable) {
    socket.destroy();
    return;
  }
  const name = agent.getName(options);
  const waiting = agent.requests[name];
  if (waiting?.length) {
    if (hasPending(socket)) {
      socket.destroy();
      return;
    }
    const request = waiting.shift();
    if (waiting.length === 0) delete agent.requests[name];
    assign(agent, request, socket);
    return;
  }
  const request = socket._httpMessage;
  const free = agent.freeSockets[name] ?? [];
  const count = free.length + (agent.sockets[name]?.length ?? 0);
  if (
    !request?.shouldKeepAlive ||
    !agent.keepAlive ||
    agent.totalSocketCount > agent.maxTotalSockets ||
    count > agent.maxSockets ||
    free.length >= agent.maxFreeSockets ||
    !agent.keepSocketAlive(socket)
  ) {
    socket.destroy();
    return;
  }
  agent.freeSockets[name] = free;
  socket._httpMessage = null;
  agent.removeSocket(socket, options);
  socket.once('error', onFreeError);
  guard(socket);
  free.push(socket);
}

function assign(agent, request, socket) {
  request.onSocket(socket);
  if (request.timeout === undefined || request.timeout === (agent.options.timeout || 0)) return;
  socket.setTimeout(request.timeout);
}

/** The options of the agent win over those of a request. */
function combine(agent, options, request) {
  const all = { __proto__: null, ...options, ...agent.options };
  if (all.socketPath) all.path = all.socketPath;
  if (!all.servername && all.servername !== '') all.servername = serverName(all, request);
  return all;
}

/** The name of the server without its port, if it isn't an address. */
function serverName(options, request) {
  let name = options.host;
  const host = request.getHeader('host');
  if (host) {
    checkString(host, 'options.headers.host');
    if (host.startsWith('[')) name = host.includes(']') ? host.slice(1, host.indexOf(']')) : host;
    else [name] = host.split(':', 1);
  }
  return isIP(name) ? '' : name;
}

function listen(agent, socket, options) {
  const listeners = {
    __proto__: null,
    free: () => agent.emit('free', socket, options),
    close() {
      agent.totalSocketCount--;
      agent.removeSocket(socket, options);
    },
    timeout() {
      if (Object.values(agent.freeSockets).some((free) => free.includes(socket))) socket.destroy();
    },
    /** The program takes over the connection. */
    agentRemove() {
      listeners.close();
      for (const name in listeners) socket.removeListener(name, listeners[name]);
    },
  };
  for (const name in listeners) socket.on(name, listeners[name]);
}

inherit(Agent, EventEmitter, {
  createConnection(...args) {
    return connect(...args);
  },
  getName(options = {}) {
    let name = `${options.host || 'localhost'}:${options.port || ''}:${options.localAddress || ''}`;
    if (options.family === 4 || options.family === 6) name += `:${options.family}`;
    if (options.socketPath) name += `:${options.socketPath}`;
    return name;
  },
  addRequest(request, options, port, localAddress) {
    const given = typeof options === 'string' ? { __proto__: null, host: options, port, localAddress } : options;
    const own = combine(this, given, request);
    const name = this.getName(own);
    this.sockets[name] ??= [];
    const free = this.freeSockets[name];
    let socket;
    if (free) {
      while (free.length > 0 && free[0].destroyed) free.shift();
      socket = take(free, this.scheduling);
      while (socket && hasPending(socket)) {
        socket.destroy();
        socket = take(free, this.scheduling);
      }
      if (free.length === 0) delete this.freeSockets[name];
    }
    const count = (free?.length ?? 0) + this.sockets[name].length;
    if (socket) {
      this.reuseSocket(socket, request);
      assign(this, request, socket);
      this.sockets[name].push(socket);
    } else if (count < this.maxSockets && this.totalSocketCount < this.maxTotalSockets) {
      this.createSocket(request, own, (error, created) => {
        if (error) request.onSocket(created, error);
        else assign(this, request, created);
      });
    } else {
      request[kOptions] = own;
      (this.requests[name] ??= []).push(request);
    }
  },
  createSocket(request, options, callback) {
    const own = combine(this, options, request);
    const timeout = request.timeout || this.options.timeout;
    if (timeout) own.timeout = timeout;
    const name = this.getName(own);
    own._agentKey = name;
    own.encoding = null;
    if (this.keepAlive) {
      own.keepAlive = this.keepAlive;
      own.keepAliveInitialDelay = this.keepAliveMsecs;
    }
    let isCreated = false;
    const onCreate = (error, socket) => {
      if (isCreated) return;
      isCreated = true;
      if (error) {
        callback(error);
        return;
      }
      (this.sockets[name] ??= []).push(socket);
      this.totalSocketCount++;
      listen(this, socket, own);
      callback(null, socket);
    };
    const socket = this.createConnection(own, onCreate);
    if (socket) onCreate(null, socket);
  },
  removeSocket(socket, options) {
    const name = this.getName(options);
    for (const sockets of socket.writable ? [this.sockets] : [this.sockets, this.freeSockets]) {
      const index = sockets[name]?.indexOf(socket) ?? -1;
      if (index === -1) continue;
      sockets[name].splice(index, 1);
      if (sockets[name].length === 0) delete sockets[name];
    }
    // A request that waited gets a new connection.
    let request = this.requests[name]?.[0];
    let own = options;
    if (request === undefined) {
      const [other] = Object.keys(this.requests);
      if (other === undefined || this.sockets[other]?.length) return;
      [request] = this.requests[other];
      own = request[kOptions];
    }
    if (!own) return;
    request[kOptions] = undefined;
    this.createSocket(request, own, (error, created) => {
      if (error) request.onSocket(null, error);
      else created.emit('free');
    });
  },
  keepSocketAlive(socket) {
    socket.setKeepAlive(true, this.keepAliveMsecs);
    socket.unref();
    let timeout = this.options.timeout || 0;
    const hint = /^timeout=(\d+)/.exec(socket._httpMessage?.res?.headers['keep-alive'])?.[1];
    if (hint) {
      // It has to be over before the server closes the connection.
      const most = Math.max(Number(hint) * 1000 - this.agentKeepAliveTimeoutBuffer, 0);
      if (most === 0) return false;
      if (most < timeout) timeout = most;
    }
    if (socket.timeout !== timeout) socket.setTimeout(timeout);
    return true;
  },
  reuseSocket(socket, request) {
    socket.removeListener('error', onFreeError);
    if (kConsume in socket) socket[kConsume] = null;
    request.reusedSocket = true;
    socket.ref();
  },
  destroy() {
    for (const sockets of [this.freeSockets, this.sockets]) {
      for (const name of Object.keys(sockets)) for (const socket of [...sockets[name]]) socket.destroy();
    }
  },
});
