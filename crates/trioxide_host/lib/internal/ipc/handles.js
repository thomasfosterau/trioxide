// The sockets and servers that `send` gives to another process along with a message.

import { EventEmitter } from 'events';
import { codedError } from 'internal/errors';
import { NativeHandle } from 'internal/handles';
import { provide, provided } from 'internal/optional';
import { _detach, _hold, _socketOf } from 'internal/net';
import { Server, Socket } from 'net';

/** The sockets of a server that this process sent to another one, which knows if they're open. */
class SentSockets extends EventEmitter {
  constructor(target, key) {
    super();
    this.key = key;
    this.target = target;
    target.once('exit', () => this.emit('exit', this));
  }
  #request(message, answer, swallowErrors, callback) {
    const { key, target } = this;
    const onClose = () => {
      target.removeListener('internalMessage', onReply);
      callback(codedError(Error, 'ERR_CHILD_CLOSED_BEFORE_REPLY', 'Child closed before reply received'));
    };
    const onReply = (reply) => {
      if (reply.cmd !== answer || reply.key !== key) return;
      target.removeListener('disconnect', onClose);
      target.removeListener('internalMessage', onReply);
      callback(null, reply);
    };
    if (!target.connected) {
      onClose();
      return;
    }
    target._send({ cmd: message, key }, undefined, swallowErrors);
    target.once('disconnect', onClose);
    target.on('internalMessage', onReply);
  }
  close(callback) {
    this.#request('NODE_SOCKET_NOTIFY_CLOSE', 'NODE_SOCKET_ALL_CLOSED', true, callback);
  }
  getConnections(callback) {
    this.#request('NODE_SOCKET_GET_COUNT', 'NODE_SOCKET_COUNT', false, (error, reply) => {
      if (error) callback(error);
      else callback(null, reply.count);
    });
  }
}

/** The sockets of a server in another process that this one got. */
class ReceivedSockets extends EventEmitter {
  constructor(target, key) {
    super();
    this.connections = 0;
    const onEmpty = () => {
      if (target.connected) target._send({ cmd: 'NODE_SOCKET_ALL_CLOSED', key }, undefined, true);
    };
    target.on('internalMessage', (message) => {
      if (message.key !== key) return;
      if (message.cmd === 'NODE_SOCKET_NOTIFY_CLOSE') {
        if (this.connections === 0) onEmpty();
        else this.once('empty', onEmpty);
      } else if (message.cmd === 'NODE_SOCKET_GET_COUNT' && target.connected) {
        target._send({ cmd: 'NODE_SOCKET_COUNT', key, count: this.connections });
      }
    });
  }
  add(socket) {
    this.connections++;
    socket.once('close', () => {
      this.connections--;
      if (this.connections === 0) this.emit('empty', this);
    });
  }
}

/** The kinds of what can be sent. `lists` has the sockets of servers by the servers' keys. */
const kinds = {
  'net.Native': {
    hold: (own) => own,
    receive: (message, own, emit) => emit(own),
  },
  'net.Server': {
    hold: _hold,
    receive(message, own, emit) {
      const server = new Server();
      server.listen(own, () => emit(server));
    },
  },
  'net.Socket': {
    hold(socket, message, { keepOpen }, target, lists) {
      const own = _hold(socket);
      if (own === undefined) return undefined;
      const { server } = socket;
      if (server) {
        const key = server._connectionKey;
        message.key = key;
        if (!lists.sent[key]) {
          lists.sent[key] = new SentSockets(target, key);
          server._setupWorker(lists.sent[key]);
        }
      }
      if (!keepOpen) _detach(socket);
      return own;
    },
    receive({ key }, own, emit, target, lists) {
      const socket = _socketOf(own);
      if (key) {
        lists.received[key] ??= new ReceivedSockets(target, key);
        lists.received[key].add(socket);
      }
      emit(socket);
    },
  },
  'dgram.Native': {
    hold: (own) => own,
    receive: (message, own, emit) => emit(own),
  },
  'dgram.Socket': {
    hold(socket, message) {
      message.dgramType = socket.type;
      return provided('dgram').hold(socket);
    },
    receive({ dgramType }, own, emit) {
      const socket = provided('dgram').createSocket(dgramType);
      socket.bind(own, () => emit(socket));
    },
  },
};

function kindOf(it) {
  if (it instanceof Socket) return 'net.Socket';
  if (it instanceof Server) return 'net.Server';
  if (it instanceof NativeHandle) return it.isPacket ? 'dgram.Native' : 'net.Native';
  if (provided('dgram')?.isSocket(it)) return 'dgram.Socket';
  throw codedError(TypeError, 'ERR_INVALID_HANDLE_TYPE', 'This handle type cannot be sent');
}

provide('ipc/handles', { NativeHandle, kindOf, kinds });
