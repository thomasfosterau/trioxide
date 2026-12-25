// The first process of a `node:cluster`, which starts the others.

import { fork } from 'child_process';
import { EventEmitter } from 'events';
import { RoundRobinServer, SharedServer } from 'internal/cluster/servers';
import { Worker, internal, sendHelper } from 'internal/cluster/worker';
import { relative } from 'path';

const SCHED_NONE = 1;
const SCHED_RR = 2;

export function createPrimary() {
  const cluster = new EventEmitter();
  const intercom = new EventEmitter();
  const servers = new Map();
  let ids = 0;
  let policy;

  const wanted = process.env.NODE_CLUSTER_SCHED_POLICY;
  Object.assign(cluster, {
    isWorker: false,
    isMaster: true,
    isPrimary: true,
    Worker,
    workers: {},
    settings: {},
    SCHED_NONE,
    SCHED_RR,
    schedulingPolicy: wanted === 'none' ? SCHED_NONE : SCHED_RR,
  });

  const send = (worker, message, handle) => sendHelper(worker.process, message, handle);

  cluster.setupPrimary = function setupPrimary(options) {
    const settings = {
      args: process.argv.slice(2),
      exec: process.argv[1],
      execArgv: process.execArgv,
      silent: false,
      ...cluster.settings,
      ...options,
    };
    cluster.settings = settings;
    process.nextTick(() => cluster.emit('setup', settings));
    if (policy !== undefined) return;
    // It can't change from now on.
    policy = cluster.schedulingPolicy;
    if (policy === SCHED_NONE || policy === SCHED_RR) return;
    const error = new Error(`Bad cluster.schedulingPolicy: ${policy}`);
    throw Object.assign(error, { code: 'ERR_INTERNAL_ASSERTION' });
  };
  cluster.setupMaster = cluster.setupPrimary;

  function removeWorker(worker) {
    delete cluster.workers[worker.id];
    if (Object.keys(cluster.workers).length === 0) intercom.emit('disconnect');
  }

  function removeServers(worker) {
    for (const [key, server] of servers) if (server.remove(worker)) servers.delete(key);
  }

  function emit(worker, event, ...args) {
    worker.emit(event, ...args);
    cluster.emit(event, worker, ...args);
  }

  const actions = {
    close(worker, { key }) {
      if (servers.get(key)?.remove(worker)) servers.delete(key);
    },
    exitedAfterDisconnect(worker, { seq }) {
      worker.exitedAfterDisconnect = true;
      send(worker, { ack: seq });
    },
    listening(worker, { address, addressType, fd, port }) {
      worker.state = 'listening';
      emit(worker, 'listening', { addressType, address, port, fd });
    },
    online(worker) {
      worker.state = 'online';
      emit(worker, 'online');
    },
    queryServer(worker, message) {
      if (worker.exitedAfterDisconnect) return;
      const { addressType, data, fd, index, port, seq } = message;
      let { address } = message;
      const key = `${address}:${port}:${addressType}:${fd}${port === 0 ? `:${index}` : ''}`;
      const known = servers.get(key);
      let server = known && !known.has(worker) ? known : undefined;
      if (server === undefined) {
        // The paths of Unix sockets have to be short.
        if (port < 0 && typeof address === 'string') {
          const short = relative(process.cwd(), address);
          if (short.length <= address.length) address = short;
        }
        const isPacket = addressType === 'udp4' || addressType === 'udp6';
        const Kind = policy !== SCHED_RR || isPacket ? SharedServer : RoundRobinServer;
        server = new Kind(key, address, message);
        if (!known) servers.set(key, server);
      }
      server.data ||= data;
      server.add(worker, (errno, reply, handle) => {
        if (!errno) servers.set(key, server);
        const own = servers.get(key)?.data;
        if (!known && errno) servers.delete(key);
        send(worker, { errno, key, ack: seq, data: own, ...reply }, handle);
      });
    },
  };

  cluster.fork = function (env) {
    cluster.setupPrimary();
    const id = ++ids;
    const { args, cwd, exec, execArgv, gid, serialization, silent, stdio, uid, windowsHide } = cluster.settings;
    const child = fork(exec, args, {
      cwd,
      env: { ...process.env, ...env, NODE_UNIQUE_ID: `${id}` },
      serialization,
      silent,
      windowsHide,
      execArgv: [...execArgv],
      stdio,
      gid,
      uid,
    });
    const worker = new Worker({ id, process: child });
    worker.on('message', function (message, handle) {
      cluster.emit('message', this, message, handle);
    });
    child.once('exit', (exitCode, signalCode) => {
      // Until it has disconnected the program may still want it.
      if (!worker.isConnected()) {
        removeServers(worker);
        removeWorker(worker);
      }
      worker.exitedAfterDisconnect = Boolean(worker.exitedAfterDisconnect);
      worker.state = 'dead';
      emit(worker, 'exit', exitCode, signalCode);
    });
    child.once('disconnect', () => {
      removeServers(worker);
      if (worker.isDead()) removeWorker(worker);
      worker.exitedAfterDisconnect = Boolean(worker.exitedAfterDisconnect);
      worker.state = 'disconnected';
      emit(worker, 'disconnect');
    });
    child.on(
      'internalMessage',
      internal(worker, (message) => {
        if (Object.hasOwn(actions, message.act)) actions[message.act](worker, message);
      }),
    );
    process.nextTick(() => cluster.emit('fork', worker));
    cluster.workers[id] = worker;
    return worker;
  };

  cluster.disconnect = function (callback) {
    const workers = Object.values(cluster.workers);
    if (workers.length === 0) process.nextTick(() => intercom.emit('disconnect'));
    else for (const worker of workers) if (worker.isConnected()) worker.disconnect();
    if (typeof callback === 'function') intercom.once('disconnect', callback);
  };

  Worker.prototype.disconnect = function () {
    this.exitedAfterDisconnect = true;
    send(this, { act: 'disconnect' });
    removeServers(this);
    removeWorker(this);
    return this;
  };
  Worker.prototype.destroy = function (signal) {
    this.process.kill(signal || 'SIGTERM');
  };
  return cluster;
}
