// Responses of `node:http2` that are files: `respondWithFile` and `respondWithFD`.

import { close, fstat, open, read } from 'fs';
import { invalidArgumentType } from 'internal/errors';
import { invalidStream, sendDirectory, sendUnseekable } from 'internal/http2/errors';
import { checkResponsePseudo, writeHeaders } from 'internal/http2/headers';
import { INTERNAL_ERROR, kHandle, kSentHeaders, kState, trackWrite } from 'internal/http2/stream';
import { provide } from 'internal/optional';

const PIECE = 64 * 1024;

const letGo = (fd) => close(fd, (error) => {
  if (error) throw error;
});

/** Answers with a part of an open file. A negative length stands for all of it, and a negative offset
 * for where the file is. */
function send(stream, fd, headers, { offset, length, waitForTrailers }, done) {
  stream[kState].areHeadersSent = true;
  let text;
  try {
    text = writeHeaders(headers, checkResponsePseudo);
  } catch (error) {
    done();
    stream.destroy(error);
    return;
  }
  stream[kSentHeaders] = headers;
  const handle = stream[kHandle];
  // The program can write nothing else, and the end is that of the file.
  stream._final = null;
  stream.end();
  handle.respond(text, false, Boolean(waitForTrailers));
  trackWrite(stream, 1);

  let position = offset;
  let left = length < 0 ? Infinity : length;
  const next = () => {
    if (left === 0) {
      handle.shutdown();
      done();
      return;
    }
    const piece = Buffer.allocUnsafe(Math.min(PIECE, left));
    read(fd, piece, 0, piece.length, position < 0 ? null : position, (error, amount) => {
      if (error || stream.destroyed) {
        done();
        if (!stream.destroyed) stream.close(INTERNAL_ERROR);
        return;
      }
      left = amount === 0 ? 0 : left - amount;
      if (position >= 0) position += amount;
      if (amount === 0) next();
      else handle.write([piece.subarray(0, amount), undefined], (failure) => (failure ? done() : next()));
    });
  };
  next();
}

/** What `statCheck` may change, and whether it lets the file be sent. */
function agree(stream, options, stat, headers, ...more) {
  const { statCheck } = options;
  if (typeof statCheck === 'function' && statCheck.call(stream, stat, headers, ...more) === false) return false;
  return !stream.headersSent;
}

const partOf = ({ offset = 0, length = -1 }) => ({ offset, length });

function respondWithDescriptor(stream, given, prepare) {
  const [options, headers] = prepare();
  const isHandle = typeof given?.hold === 'function';
  if (!isHandle && typeof given !== 'number') {
    throw invalidArgumentType('fd', 'of type number or an instance of FileHandle', given);
  }
  const fd = isHandle ? given.fd : given;
  const release = isHandle ? given.hold() : () => {};
  const { waitForTrailers } = options;
  if (options.statCheck === undefined) {
    send(stream, fd, headers, { ...partOf(options), waitForTrailers }, release);
    return;
  }
  fstat(fd, (error, stat) => {
    const part = partOf(options);
    if (error) stream.destroy(error);
    else if (stream.destroyed || stream.closed) stream.destroy(invalidStream());
    else if (agree(stream, options, stat, headers, part)) {
      send(stream, fd, headers, { ...part, waitForTrailers }, release);
      return;
    }
    release();
  });
}

function respondWithPath(stream, path, options, headers) {
  const fail = (error) => {
    if (options.onError) options.onError(error);
    else stream.destroy(error);
  };
  open(path, 'r', (openError, fd) => {
    if (openError) {
      fail(openError);
      return;
    }
    const done = () => letGo(fd);
    if (stream.destroyed || stream.closed) {
      done();
      return;
    }
    fstat(fd, (error, stat) => {
      const part = partOf(options);
      const isPart = options.offset !== undefined || options.length !== undefined;
      let failure = error;
      if (!error && stat.isDirectory()) failure = sendDirectory();
      else if (!error && !stat.isFile() && isPart) failure = sendUnseekable();
      if (failure) {
        done();
        fail(failure);
      } else if (stream.destroyed || stream.closed) {
        done();
        stream.destroy(invalidStream());
      } else if (!agree(stream, options, stat, headers)) done();
      else {
        if (stat.isFile()) {
          const rest = stat.size - part.offset;
          part.length = part.length < 0 ? rest : Math.min(rest, part.length);
          headers['content-length'] = part.length;
        } else part.offset = -1;
        send(stream, fd, headers, { ...part, waitForTrailers: options.waitForTrailers }, done);
      }
    });
  });
}

provide('http2Files', { respondWithDescriptor, respondWithPath });
