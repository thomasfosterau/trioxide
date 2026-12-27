// `process.stdin`

import { systemError } from 'internal/errors';
import { provide } from 'internal/optional';
import { _stopReading } from 'internal/net';
import { Socket } from 'net';
import { Readable } from 'stream';
import { ReadStream } from 'tty';
import { close, open, read_start, read_stop } from 'native:tcp';
import { is_file, is_terminal } from 'native:tty';

/** The end at once, where there is no input. */
function nothing() {
  const stream = new Readable({ read() {} });
  stream.push(null);
  return stream;
}

/** A file, which stays open after its end. */
function fileStream(handle) {
  const receive = (data) => {
    if (Array.isArray(data)) stream.destroy(systemError(data, 'read'));
    else if (data !== undefined) {
      if (!stream.push(data)) read_stop(handle);
    } else {
      close(handle);
      stream.push(null);
    }
  };
  const stream = new Readable({
    autoDestroy: false,
    highWaterMark: 65536,
    read: () => read_start(handle, receive),
  });
  return stream;
}

function create() {
  if (is_terminal(0)) return new ReadStream(0);
  const handle = open(0);
  if (typeof handle !== 'number') return nothing();
  if (is_file(0)) return fileStream(handle);
  return new Socket({ handle, readable: true, writable: false, pauseOnCreate: true });
}

let stdin;
provide('process/input', () => {
  if (stdin === undefined) {
    stdin = create();
    stdin.fd = 0;
    // What is paused doesn't keep the program running.
    stdin.on('pause', () => {
      process.nextTick(() => {
        if (stdin.readableFlowing) return;
        stdin._readableState.reading = false;
        if (stdin instanceof Socket) _stopReading(stdin);
      });
    });
  }
  return stdin;
});
/** What a worker reads, whose owner has the program's input. */
provide('process/set_input', (stream = nothing()) => {
  stdin = Object.assign(stream, { fd: 0 });
});
