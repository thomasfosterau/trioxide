// The servers that the first process of a `node:cluster` has for the others.

import { provided } from 'internal/optional';
import { _acceptWith, _bind, _holdDescriptor, _passOn } from 'internal/net';
import { createServer } from 'net';
import { sendHelper } from 'internal/cluster/worker';

/** Listens itself, and gives each connection to the next worker that's free. */
export class RoundRobinServer {
  #server = createServer();
  #isListening = false;
  #workers = new Map();
  #free = new Map();
  #waiting = new Set();

  constructor(key, address, { backlog, fd, flags, port, readableAll, writableAll }) {
    this.key = key;
    _acceptWith(this.#server, (handle) => this.#distribute(_passOn(handle)));
    if (fd >= 0) this.#server.listen({ fd, backlog });
    else if (port >= 0) this.#server.listen({ port, host: address, ipv6Only: Boolean(flags & 1), backlog });
    else this.#server.listen({ path: address, backlog, readableAll, writableAll });
    this.#server.once('listening', () => {
      this.#isListening = true;
    });
  }

  add(worker, answer) {
    this.#workers.set(worker.id, worker);
    const done = () => {
      const name = this.#server.address();
      answer(null, typeof name === 'object' && name !== null ? { sockname: name } : null, null);
      this.#handOff(worker);
    };
    if (this.#isListening) {
      done();
      return;
    }
    this.#server.once('listening', done);
    this.#server.once('error', (error) => answer(error.errno, null));
  }

  has(worker) {
    return this.#workers.has(worker.id);
  }

  /** Returns whether that was the last worker. */
  remove(worker) {
    if (!this.#workers.delete(worker.id)) return false;
    this.#free.delete(worker.id);
    if (this.#workers.size > 0) return false;
    for (const connection of this.#waiting) connection.close();
    this.#waiting.clear();
    this.#server.close();
    return true;
  }

  #distribute(connection) {
    this.#waiting.add(connection);
    const [next] = this.#free;
    if (next === undefined) return;
    this.#free.delete(next[0]);
    this.#handOff(next[1]);
  }

  #handOff(worker) {
    if (!this.has(worker)) return;
    const [connection] = this.#waiting;
    if (connection === undefined) {
      this.#free.set(worker.id, worker);
      return;
    }
    this.#waiting.delete(connection);
    sendHelper(worker.process, { act: 'newconn', key: this.key }, connection, (reply) => {
      if (reply.accepted) connection.close();
      else this.#distribute(connection);
      this.#handOff(worker);
    });
  }
}

/** Gives the socket itself to the workers. */
export class SharedServer {
  #own;
  #errno = 0;
  #workers = new Set();

  constructor(key, address, { addressType, fd, flags, port, readableAll, writableAll }) {
    this.key = key;
    const isPacket = addressType === 'udp4' || addressType === 'udp6';
    let own;
    if (fd >= 0) own = _holdDescriptor(fd, isPacket);
    else if (isPacket) own = provided('dgram').bind(address, port, flags);
    else own = _bind(address, port, Boolean(flags & 1), { readableAll, writableAll });
    if (Array.isArray(own)) [, this.#errno] = own;
    else this.#own = own;
  }

  add(worker, answer) {
    this.#workers.add(worker.id);
    answer(this.#errno, null, this.#own);
  }

  has(worker) {
    return this.#workers.has(worker.id);
  }

  remove(worker) {
    if (!this.#workers.delete(worker.id) || this.#workers.size > 0) return false;
    this.#own?.close();
    return true;
  }
}
