// A worker of a `node:cluster`: its servers are those of the process that started it.

import { EventEmitter } from 'events';
import { numberedError } from 'internal/child_process';
import { Worker, internal, sendHelper } from 'internal/cluster/worker';
import { resolve } from 'path';

const { clearInterval, setInterval } = globalThis;
const LONGEST = 2 ** 31 - 1;

export function createChild() {
  const cluster = new EventEmitter();
  const servers = new Map();
  /** How many servers there were at each address, and which are left. */
  const indexes = new Map();

  Object.assign(cluster, { isWorker: true, isMaster: false, isPrimary: false, worker: null, Worker });
  const send = (message, callback) => sendHelper(process, message, null, callback);

  function onConnection({ key, seq }, connection) {
    const server = servers.get(key);
    const { owner } = server ?? {};
    const isFull =
      owner?.maxConnections != null && owner._connections >= owner.maxConnections && !owner.dropMaxConnection;
    const accepted = server !== undefined && !isFull;
    send({ ack: seq, accepted });
    if (accepted) server.accept(connection);
    else connection.close();
  }

  cluster._setupWorker = function () {
    const worker = new Worker({ id: process.env.NODE_UNIQUE_ID | 0, process, state: 'online' });
    cluster.worker = worker;
    process.once('disconnect', () => {
      worker.emit('disconnect');
      // The first process is gone, say.
      if (!worker.exitedAfterDisconnect) process.exit(0);
    });
    process.on(
      'internalMessage',
      internal(worker, (message, handle) => {
        if (message.act === 'newconn') onConnection(message, handle);
        else if (message.act === 'disconnect') leave(worker, true);
      }),
    );
    send({ act: 'online' });
  };

  /**
   * Finds a server's socket. `callback` gets an error, or a handle and what to call when the server
   * closes it.
   */
  cluster._getServer = function (server, options, callback) {
    let { address } = options;
    if (options.port < 0 && typeof address === 'string') address = resolve(address);
    const place = [address, options.port, options.addressType, options.fd].join(':');
    if (!indexes.has(place)) indexes.set(place, { next: 0, left: new Set() });
    const own = indexes.get(place);
    const index = own.next++;
    own.left.add(index);
    const forget = (key) => {
      send({ act: 'close', key });
      servers.delete(key);
      own.left.delete(index);
      if (own.left.size === 0) indexes.delete(place);
    };

    const message = { act: 'queryServer', index, data: null, ...options, address };
    if (server._getServerData) message.data = server._getServerData();
    send(message, ({ data, errno, key, sockname }, handle) => {
      if (typeof server._setServerData === 'function') server._setServerData(data);
      if (errno) callback(errorAt(errno, options));
      else if (handle) {
        servers.set(key, { owner: server });
        callback(null, handle, () => forget(key));
      } else {
        const fake = createHandle(sockname, () => forget(key));
        servers.set(key, fake);
        const isTaken = options.port > 0 && sockname && sockname.port !== options.port;
        callback(isTaken ? errorAt(-98, options) : null, fake);
      }
    });
    server.once('listening', () => {
      if (!indexes.has(place)) return;
      cluster.worker.state = 'listening';
      const at = server.address();
      send({ ...message, act: 'listening', port: at?.port || options.port });
    });
  };

  function leave(worker, isAsked) {
    worker.exitedAfterDisconnect = true;
    let left = 1;
    const check = () => {
      if (--left > 0) return;
      if (isAsked) process.disconnect();
      else send({ act: 'exitedAfterDisconnect' }, () => process.disconnect());
    };
    for (const { owner } of servers.values()) {
      left++;
      owner.close(check);
    }
    servers.clear();
    check();
  }

  Worker.prototype.disconnect = function () {
    if (this.state !== 'disconnecting' && this.state !== 'destroying') {
      this.state = 'disconnecting';
      leave(this, false);
    }
    return this;
  };
  Worker.prototype.destroy = function () {
    if (this.state === 'destroying') return;
    this.exitedAfterDisconnect = true;
    if (!this.isConnected()) process.exit(0);
    this.state = 'destroying';
    send({ act: 'exitedAfterDisconnect' }, () => process.disconnect());
    process.once('disconnect', () => process.exit(0));
  };
  return cluster;
}

/** What stands for the socket of a server that gets its connections from the first process. */
function createHandle(address, closed) {
  let timer = null;
  let isOpen = true;
  const handle = {
    address,
    owner: null,
    ref() {
      timer ??= setInterval(() => {}, LONGEST);
    },
    unref() {
      clearInterval(timer);
      timer = null;
    },
    close() {
      if (!isOpen) return;
      isOpen = false;
      this.unref();
      closed();
    },
  };
  handle.ref();
  return handle;
}

function errorAt(errno, { address, port }) {
  const error = numberedError(errno, 'bind');
  if (port > 0) error.message += ` ${address}:${port}`;
  else if (address) error.message += ` ${address}`;
  error.address = address;
  if (port) error.port = port;
  return error;
}
