// node:readline

import { addAbortListener } from 'events';
import { AbortError } from 'internal/errors';
import { clearLine, clearScreenDown, cursorTo, moveCursor } from 'internal/readline/cursor';
import { InterfaceConstructor, checkSignal } from 'internal/readline/interface';
import { emitKeypressEvents } from 'internal/readline/keys';
import promises from 'readline/promises';
import { inspect, promisify } from 'util';

export { clearLine, clearScreenDown, cursorTo, emitKeypressEvents, moveCursor, promises };

/** A completer calls back with what it found, unless it takes only the line. */
const calling = (completer) =>
  typeof completer === 'function' && completer.length !== 2
    ? (line, callback) => callback(null, completer(line))
    : completer;

export function Interface(input, output, completer, terminal) {
  if (!(this instanceof Interface)) return new Interface(input, output, completer, terminal);
  if (input?.input && typeof input.completer === 'function') input.completer = calling(input.completer);
  InterfaceConstructor.call(this, input, output, calling(completer), terminal);
  if (process.env.TERM === 'dumb') this._ttyWrite = writeSimply;
}
Object.setPrototypeOf(Interface.prototype, InterfaceConstructor.prototype);
Object.setPrototypeOf(Interface, InterfaceConstructor);

/** What keys do in a terminal without escape sequences. */
function writeSimply(text, key = {}) {
  if (key.name === 'escape') return;
  if (key.name !== 'enter') this._sawReturnAt = 0;
  if (key.ctrl && (key.name === 'c' || key.name === 'd')) {
    if (key.name === 'c' && this.listenerCount('SIGINT') > 0) this.emit('SIGINT');
    else this.close();
  } else if (key.name === 'return') {
    this._sawReturnAt = Date.now();
    this._line();
  } else if (key.name === 'enter') {
    if (this._sawReturnAt === 0 || Date.now() - this._sawReturnAt > this.crlfDelay) this._line();
    this._sawReturnAt = 0;
  } else if (typeof text === 'string' && text) {
    this.line += text;
    this.cursor += text.length;
    this._writeToOutput(text);
  }
}

const toOptions = (options) => (options !== null && typeof options === 'object' ? options : {});

function question(query, options, callback) {
  let done = typeof options === 'function' ? options : callback;
  const { signal } = toOptions(options);
  if (signal) {
    checkSignal(signal);
    if (signal.aborted) return;
    const listening = addAbortListener(signal, () => this._questionCancel());
    const own = done;
    done = (answer) => {
      listening[Symbol.dispose]();
      return own?.(answer);
    };
  }
  if (typeof done === 'function') this._question(query, done);
}
question[promisify.custom] = function (query, options) {
  const { signal } = toOptions(options);
  const aborted = () => new AbortError(undefined, { cause: signal.reason });
  if (signal?.aborted) return Promise.reject(aborted());
  return new Promise((resolve, reject) => {
    let done = resolve;
    if (signal) {
      const listening = addAbortListener(signal, () => reject(aborted()));
      done = (answer) => {
        listening[Symbol.dispose]();
        resolve(answer);
      };
    }
    this.question(query, toOptions(options), done);
  });
};
Interface.prototype.question = question;

Interface.prototype._tabComplete = function (wasTab) {
  this.pause();
  this.completer(this.line.slice(0, this.cursor), (error, completed) => {
    this.resume();
    if (error) this._writeToOutput(`Tab completion error: ${inspect(error)}`);
    else this._tabCompleter(wasTab, completed);
  });
};

export function createInterface(input, output, completer, terminal) {
  return new Interface(input, output, completer, terminal);
}

export default {
  Interface,
  clearLine,
  clearScreenDown,
  createInterface,
  cursorTo,
  emitKeypressEvents,
  moveCursor,
  promises,
};
