// node:readline/promises

import { addAbortListener } from 'events';
import { AbortError, checkBoolean, checkInteger, invalidArgumentType } from 'internal/errors';
import { CLEAR_DOWN, clearingLine, moving, toColumn, toPosition } from 'internal/readline/cursor';
import { InterfaceConstructor, checkSignal } from 'internal/readline/interface';

export class Interface extends InterfaceConstructor {
  question(query, options = {}) {
    return new Promise((resolve, reject) => {
      const signal = options?.signal;
      let done = resolve;
      if (signal) {
        checkSignal(signal);
        const aborted = () => new AbortError(undefined, { cause: signal.reason });
        if (signal.aborted) {
          reject(aborted());
          return;
        }
        const listening = addAbortListener(signal, () => {
          this._questionCancel();
          reject(aborted());
        });
        done = (answer) => {
          listening[Symbol.dispose]();
          resolve(answer);
        };
      }
      this._questionReject = reject;
      this._question(query, done);
    });
  }
}

export class Readline {
  #isAutomatic = false;
  #stream;
  #waiting = [];

  constructor(stream, options = undefined) {
    if (stream?.writable !== true) throw invalidArgumentType('stream', 'an instance of Writable', stream);
    this.#stream = stream;
    if (options?.autoCommit != null) {
      checkBoolean(options.autoCommit, 'options.autoCommit');
      this.#isAutomatic = options.autoCommit;
    }
  }
  #add(sequence) {
    if (this.#isAutomatic) process.nextTick(() => this.#stream.write(sequence));
    else this.#waiting.push(sequence);
    return this;
  }
  cursorTo(x, y = undefined) {
    checkInteger(x, 'x');
    if (y != null) checkInteger(y, 'y');
    return this.#add(y == null ? toColumn(x) : toPosition(x, y));
  }
  moveCursor(dx, dy) {
    if (!dx && !dy) return this;
    checkInteger(dx, 'dx');
    checkInteger(dy, 'dy');
    return this.#add(moving(dx, dy));
  }
  clearLine(direction) {
    checkInteger(direction, 'dir', -1, 1);
    return this.#add(clearingLine(direction));
  }
  clearScreenDown() {
    return this.#add(CLEAR_DOWN);
  }
  commit() {
    return new Promise((resolve) => {
      this.#stream.write(this.#waiting.join(''), resolve);
      this.#waiting = [];
    });
  }
  rollback() {
    this.#waiting = [];
    return this;
  }
}

export function createInterface(input, output, completer, terminal) {
  return new Interface(input, output, completer, terminal);
}

export default { Interface, Readline, createInterface };
