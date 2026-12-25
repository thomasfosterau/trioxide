// `process.stdout` and `process.stderr` as streams, in the programs that do more than write to them.

import { provide } from 'internal/optional';
import { Writable } from 'stream';
import { WriteStream } from 'tty';
import { is_terminal, set_console_streams, write } from 'native:tty';

/** A file or a pipe, which gets each write at once. */
class Output extends Writable {
  constructor(fd) {
    super({ decodeStrings: false });
    this._fd = fd;
  }
  _write(chunk, encoding, callback) {
    write(this._fd, chunk, encoding);
    callback();
  }
}

/** The system closes these when the program ends. */
function keepOpen(error, callback) {
  callback(error);
}

function create(fd) {
  const stream = is_terminal(fd) ? new WriteStream(fd) : new Output(fd);
  if (stream.isTTY) process.on('SIGWINCH', () => stream._refreshSize());
  Object.assign(stream, { fd, _isStdio: true, _destroy: keepOpen, destroySoon: stream.destroy });
  return stream;
}

let streams;
provide('process/output', () => {
  streams ??= start();
  return streams;
});

function start() {
  const stdout = create(1);
  const stderr = create(2);
  set_console_streams(stdout, stderr);
  return { stdout, stderr };
}
