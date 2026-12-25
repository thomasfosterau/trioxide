// What the processes of a `node:cluster` have in common.

import { EventEmitter } from 'events';

export function Worker(options) {
  if (!(this instanceof Worker)) return new Worker(options);
  EventEmitter.call(this);
  if (options === null || typeof options !== 'object') options = {};
  this.exitedAfterDisconnect = undefined;
  this.state = options.state || 'none';
  this.id = options.id | 0;
  if (options.process) {
    this.process = options.process;
    this.process.on('error', (code, signal) => this.emit('error', code, signal));
    this.process.on('message', (message, handle) => this.emit('message', message, handle));
  }
}
Object.setPrototypeOf(Worker.prototype, EventEmitter.prototype);
Object.setPrototypeOf(Worker, EventEmitter);

Worker.prototype.kill = function (...args) {
  this.destroy(...args);
};
Worker.prototype.send = function (...args) {
  return this.process.send(...args);
};
Worker.prototype.isDead = function () {
  return this.process.exitCode != null || this.process.signalCode != null;
};
Worker.prototype.isConnected = function () {
  return this.process.connected;
};

const callbacks = new Map();
let sequence = 0;

/** Sends a message that the program doesn't see. `callback` gets the answer. */
export function sendHelper(target, message, handle, callback) {
  if (!target.connected) return false;
  const seq = sequence++;
  if (typeof callback === 'function') callbacks.set(seq, callback);
  return target.send({ cmd: 'NODE_CLUSTER', ...message, seq }, handle);
}

/** A listener for such messages, but for the answers. */
export function internal(worker, listener) {
  return (message, handle) => {
    if (message.cmd !== 'NODE_CLUSTER') return;
    const callback = message.ack === undefined ? undefined : callbacks.get(message.ack);
    if (callback !== undefined) callbacks.delete(message.ack);
    (callback ?? listener).call(worker, message, handle);
  };
}
