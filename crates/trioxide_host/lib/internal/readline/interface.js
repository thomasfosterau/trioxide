// What `node:readline` and `node:readline/promises` share: lines from a stream, and an editor for
// them in a terminal. Its methods whose names start with `_` are Node's, which programs override.

import { EventEmitter, addAbortListener, on } from 'events';
import {
  AbortError,
  checkNumber,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { clearScreenDown, cursorTo, moveCursor } from 'internal/readline/cursor';
import { ESCAPE_CODE_TIMEOUT, emitKeypressEvents, lengthAt, lengthBefore } from 'internal/readline/keys';
import { StringDecoder } from 'string_decoder';
import { inspect, string_width } from 'native:util';

const LEAST_CRLF_DELAY = 100;
const MOST_KILLED = 32;
const MOST_UNDONE = 2048;
const LINE_ENDING = /\r?\n|\r(?!\n)/g;

export const checkSignal = (signal) => {
  if (signal === null || typeof signal !== 'object' || !('aborted' in signal)) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
};

const withoutEscapes = (text) => text.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '');

/** How far back the word before the end of a text starts. */
const wordBefore = (text) => /^\s*(?:[^\w\s]+|\w+)?/.exec([...text].reverse().join(''))[0].length;

function commonPrefix(texts) {
  const sorted = texts.toSorted();
  const first = sorted.at(0) ?? '';
  const last = sorted.at(-1) ?? '';
  let length = 0;
  while (length < first.length && first[length] === last[length]) length++;
  return first.slice(0, length);
}

export function InterfaceConstructor(input, output, completer, terminal) {
  this._sawReturnAt = 0;
  this.isCompletionEnabled = true;
  this._sawKeyPress = false;
  this._previousKey = null;
  this.escapeCodeTimeout = ESCAPE_CODE_TIMEOUT;
  this.tabSize = 8;
  EventEmitter.call(this);

  const options = input?.input ? input : { input, output, completer, terminal };
  const { crlfDelay, history = [], historySize = 30, signal } = options;
  if (options.tabSize !== undefined) {
    checkNumber(options.tabSize, 'tabSize');
    if (!Number.isInteger(options.tabSize)) throw outOfRange('tabSize', 'an integer', options.tabSize);
    if (options.tabSize < 1 || options.tabSize > 0xffffffff) {
      throw outOfRange('tabSize', '>= 1 && <= 4294967295', options.tabSize);
    }
    this.tabSize = options.tabSize;
  }
  if (options.escapeCodeTimeout !== undefined) {
    if (!Number.isFinite(options.escapeCodeTimeout)) {
      throw invalidArgumentValue('input.escapeCodeTimeout', this.escapeCodeTimeout);
    }
    this.escapeCodeTimeout = options.escapeCodeTimeout;
  }
  if (signal) checkSignal(signal);
  if (options.completer !== undefined && typeof options.completer !== 'function') {
    throw invalidArgumentValue('completer', options.completer);
  }
  if (!Array.isArray(history)) throw invalidArgumentType('history', 'an instance of Array', history);
  checkNumber(historySize, 'historySize');
  if (!(historySize >= 0)) throw outOfRange('historySize', '>= 0', historySize);

  this.line = '';
  this._substringSearch = null;
  this.output = options.output;
  this.input = options.input;
  this._undoStack = [];
  this._redoStack = [];
  this.history = history;
  this.historySize = historySize;
  this._killRing = [];
  this._killRingCursor = 0;
  this.removeHistoryDuplicates = Boolean(options.removeHistoryDuplicates);
  this.crlfDelay = crlfDelay ? Math.max(LEAST_CRLF_DELAY, crlfDelay) : LEAST_CRLF_DELAY;
  this.completer = options.completer;
  this.setPrompt(options.prompt ?? '> ');
  this.terminal = Boolean(options.terminal ?? this.output?.isTTY);

  const listeners = { error: (error) => this.emit('error', error) };
  if (this.terminal) {
    emitKeypressEvents(this.input, this);
    listeners.keypress = (text, key) => {
      this._ttyWrite(text, key);
      // Half of a pair alone would show as something else.
      const code = key?.sequence?.codePointAt(0);
      if (code >= 0xd800 && code <= 0xdfff) this._refreshLine();
    };
    listeners.end = () => {
      if (typeof this.line === 'string' && this.line.length > 0) this.emit('line', this.line);
      this.close();
    };
    this._setRawMode(true);
    this.cursor = 0;
    this.historyIndex = -1;
    const onResize = () => this._refreshLine();
    this.output?.on('resize', onResize);
    this.once('close', () => this.output?.removeListener('resize', onResize));
  } else {
    this._decoder = new StringDecoder('utf8');
    listeners.data = (data) => this._normalWrite(data);
    listeners.end = () => {
      if (typeof this._line_buffer === 'string' && this._line_buffer.length > 0) {
        this.emit('line', this._line_buffer);
      }
      this.close();
    };
  }
  for (const [name, listener] of Object.entries(listeners)) this.input.on(name, listener);
  this.once('close', () => {
    for (const [name, listener] of Object.entries(listeners)) this.input.removeListener(name, listener);
  });

  if (signal) {
    const onAborted = () => this.close();
    if (signal.aborted) process.nextTick(onAborted);
    else {
      const listening = addAbortListener(signal, onAborted);
      this.once('close', () => listening[Symbol.dispose]());
    }
  }
  this.input.resume();
}
Object.setPrototypeOf(InterfaceConstructor.prototype, EventEmitter.prototype);
Object.setPrototypeOf(InterfaceConstructor, EventEmitter);

/** What the keys do that are pressed along with Ctrl. */
const CONTROL = {
  __proto__: null,
  c(reader) {
    if (reader.listenerCount('SIGINT') > 0) reader.emit('SIGINT');
    else abandon(reader, 'Aborted with Ctrl+C');
  },
  h: (reader) => reader._deleteLeft(),
  d(reader) {
    if (reader.cursor === 0 && reader.line.length === 0) abandon(reader, 'Aborted with Ctrl+D');
    else if (reader.cursor < reader.line.length) reader._deleteRight();
  },
  u: (reader) => reader._deleteLineLeft(),
  k: (reader) => reader._deleteLineRight(),
  a: (reader) => reader._moveCursor(-Infinity),
  e: (reader) => reader._moveCursor(Infinity),
  b: (reader) => reader._moveCursor(-lengthBefore(reader.line, reader.cursor)),
  f: (reader) => reader._moveCursor(lengthAt(reader.line, reader.cursor)),
  l(reader) {
    cursorTo(reader.output, 0, 0);
    clearScreenDown(reader.output);
    reader._refreshLine();
  },
  n: (reader) => reader._historyNext(),
  p: (reader) => reader._historyPrev(),
  y: (reader) => reader._yank(),
  z(reader) {
    if (process.platform === 'win32') return;
    if (reader.listenerCount('SIGTSTP') > 0) {
      reader.emit('SIGTSTP');
      return;
    }
    process.once('SIGCONT', () => {
      if (!reader.paused) {
        reader.pause();
        reader.emit('SIGCONT');
      }
      reader._setRawMode(true);
      reader._refreshLine();
    });
    reader._setRawMode(false);
    process.kill(process.pid, 'SIGTSTP');
  },
  w: (reader) => reader._deleteWordLeft(),
  backspace: (reader) => reader._deleteWordLeft(),
  delete: (reader) => reader._deleteWordRight(),
  left: (reader) => reader._wordLeft(),
  right: (reader) => reader._wordRight(),
};

const META = {
  __proto__: null,
  b: (reader) => reader._wordLeft(),
  f: (reader) => reader._wordRight(),
  d: (reader) => reader._deleteWordRight(),
  delete: (reader) => reader._deleteWordRight(),
  backspace: (reader) => reader._deleteWordLeft(),
  y: (reader) => reader._yankPop(),
};

const PLAIN = {
  __proto__: null,
  return(reader) {
    reader._sawReturnAt = Date.now();
    reader._line();
  },
  enter(reader) {
    if (reader._sawReturnAt === 0 || Date.now() - reader._sawReturnAt > reader.crlfDelay) reader._line();
    reader._sawReturnAt = 0;
  },
  backspace: (reader) => reader._deleteLeft(),
  delete: (reader) => reader._deleteRight(),
  left: (reader) => reader._moveCursor(-lengthBefore(reader.line, reader.cursor)),
  right: (reader) => reader._moveCursor(lengthAt(reader.line, reader.cursor)),
  home: (reader) => reader._moveCursor(-Infinity),
  end: (reader) => reader._moveCursor(Infinity),
  up: (reader) => reader._historyPrev(),
  down: (reader) => reader._historyNext(),
};

function abandon(reader, reason) {
  reader.close();
  reader._questionReject?.(new AbortError(reason));
}

/** The nearest line of the history that starts with what is searched for, in a direction. */
function search(reader, step) {
  const wanted = reader._substringSearch ?? '';
  const { history } = reader;
  let index = reader.historyIndex + step;
  while (
    index >= 0 &&
    index < history.length &&
    (!history[index].startsWith(wanted) || reader.line === history[index])
  ) {
    index += step;
  }
  reader._pushToUndoStack(reader.line, reader.cursor);
  reader.line = index === -1 || index === history.length ? wanted : history[index];
  reader.historyIndex = index;
  reader.cursor = reader.line.length;
  reader._refreshLine();
}

/** Goes back or forth between what was undone and what can be. */
function travel(reader, from, to) {
  if (from.length === 0) return;
  to.push({ text: reader.line, cursor: reader.cursor });
  ({ text: reader.line, cursor: reader.cursor } = from.pop());
  reader._refreshLine();
}

const methods = {
  get columns() {
    return this.output?.columns || Infinity;
  },
  setPrompt(prompt) {
    this._prompt = prompt;
  },
  getPrompt() {
    return this._prompt;
  },
  _setRawMode(mode) {
    const { isRaw } = this.input;
    if (typeof this.input.setRawMode === 'function') this.input.setRawMode(mode);
    return isRaw;
  },
  prompt(preserveCursor) {
    if (this.paused) this.resume();
    if (this.terminal && process.env.TERM !== 'dumb') {
      if (!preserveCursor) this.cursor = 0;
      this._refreshLine();
    } else this._writeToOutput(this._prompt);
  },
  _question(query, callback) {
    if (this.closed) throw codedError(Error, 'ERR_USE_AFTER_CLOSE', 'readline was closed');
    if (!this._questionCallback) {
      this._oldPrompt = this._prompt;
      this.setPrompt(query);
      this._questionCallback = callback;
    }
    this.prompt();
  },
  _onLine(line) {
    const callback = this._questionCallback;
    if (!callback) {
      this.emit('line', line);
      return;
    }
    this._questionCallback = null;
    this.setPrompt(this._oldPrompt);
    callback(line);
  },
  _questionCancel() {
    if (!this._questionCallback) return;
    this._questionCallback = null;
    this.setPrompt(this._oldPrompt);
    this.clearLine();
  },
  _writeToOutput(text) {
    checkString(text, 'stringToWrite');
    this.output?.write(text);
  },
  _addHistory() {
    if (this.line.length === 0) return '';
    if (this.historySize === 0 || this.line.trim().length === 0) return this.line;
    const { history } = this;
    if (history[0] !== this.line) {
      const same = this.removeHistoryDuplicates ? history.indexOf(this.line) : -1;
      if (same !== -1) history.splice(same, 1);
      history.unshift(this.line);
      if (history.length > this.historySize) history.pop();
    }
    this.historyIndex = -1;
    // A listener may take the line out, a password say.
    const [line] = history;
    this.emit('history', history);
    return line;
  },
  _refreshLine() {
    const text = this._prompt + this.line;
    const end = this._getDisplayPos(text);
    const cursor = this.getCursorPos();
    if (this.prevRows > 0) moveCursor(this.output, 0, -this.prevRows);
    cursorTo(this.output, 0);
    clearScreenDown(this.output);
    this._writeToOutput(text);
    // Makes the terminal start the next line.
    if (end.cols === 0) this._writeToOutput(' ');
    cursorTo(this.output, cursor.cols);
    if (end.rows > cursor.rows) moveCursor(this.output, 0, cursor.rows - end.rows);
    this.prevRows = cursor.rows;
  },
  close() {
    if (this.closed) return;
    this.pause();
    if (this.terminal) this._setRawMode(false);
    this.closed = true;
    this.emit('close');
  },
  pause() {
    if (this.paused) return;
    this.input.pause();
    this.paused = true;
    this.emit('pause');
    return this;
  },
  resume() {
    if (!this.paused) return;
    this.input.resume();
    this.paused = false;
    this.emit('resume');
    return this;
  },
  write(data, key) {
    if (this.paused) this.resume();
    if (this.terminal) this._ttyWrite(data, key);
    else this._normalWrite(data);
  },
  _normalWrite(data) {
    if (data === undefined) return;
    let text = this._decoder.write(data);
    if (this._sawReturnAt && Date.now() - this._sawReturnAt <= this.crlfDelay) {
      if (text.startsWith('\n')) text = text.slice(1);
      this._sawReturnAt = 0;
    }
    if (!/[\r\n]/.test(text)) {
      if (text !== '') this._line_buffer = (this._line_buffer ?? '') + text;
      return;
    }
    if (this._line_buffer) text = this._line_buffer + text;
    this._sawReturnAt = text.endsWith('\r') ? Date.now() : 0;
    const lines = text.split(LINE_ENDING);
    this._line_buffer = lines.pop();
    for (const line of lines) this._onLine(line);
  },
  _insertString(text) {
    this._pushToUndoStack(this.line, this.cursor);
    const isAtEnd = this.cursor >= this.line.length;
    const before = this.getCursorPos();
    this.line = this.line.slice(0, this.cursor) + text + this.line.slice(this.cursor);
    this.cursor += text.length;
    const isShown = !this.isCompletionEnabled || (isAtEnd && before.rows >= this.getCursorPos().rows);
    if (isShown) this._writeToOutput(text);
    else this._refreshLine();
  },
  async _tabComplete(wasTab) {
    this.pause();
    let completed;
    try {
      completed = await this.completer(this.line.slice(0, this.cursor));
    } catch (error) {
      this._writeToOutput(`Tab completion error: ${inspect(error)}`);
      return;
    } finally {
      this.resume();
    }
    this._tabCompleter(wasTab, completed);
  },
  _tabCompleter(wasTab, [completions, completed]) {
    if (!completions || completions.length === 0) return;
    const prefix = commonPrefix(completions.filter((text) => text !== ''));
    if (prefix.startsWith(completed) && prefix.length > completed.length) {
      this._insertString(prefix.slice(completed.length));
      return;
    }
    if (!completed.startsWith(prefix)) {
      const start = this.cursor - completed.length;
      this.line = this.line.slice(0, start) + prefix + this.line.slice(this.cursor);
      this.cursor = start + prefix.length;
      this._refreshLine();
      return;
    }
    // The second tab shows them all.
    if (!wasTab) return;
    this._pushToUndoStack(this.line, this.cursor);
    const widths = completions.map((text) => string_width(withoutEscapes(text)));
    const width = Math.max(...widths) + 2;
    const across = this.columns === Infinity ? 1 : Math.floor(this.columns / width) || 1;
    let shown = '\r\n';
    let column = 0;
    let gap = 0;
    for (const [index, text] of completions.entries()) {
      if (text === '' || column === across) {
        shown += '\r\n';
        column = 0;
        gap = 0;
      } else shown += ' '.repeat(gap);
      if (text === '') shown += '\r\n';
      else {
        shown += text;
        gap = width - widths[index];
        column++;
      }
    }
    if (column !== 0) shown += '\r\n\r\n';
    this._writeToOutput(shown);
    this._refreshLine();
  },
  _wordLeft() {
    if (this.cursor > 0) this._moveCursor(-wordBefore(this.line.slice(0, this.cursor)));
  },
  _wordRight() {
    if (this.cursor >= this.line.length) return;
    this._moveCursor(/^(?:\s+|[^\w\s]+|\w+)\s*/.exec(this.line.slice(this.cursor))[0].length);
  },
  _deleteLeft() {
    if (this.cursor > 0) remove(this, lengthBefore(this.line, this.cursor), 0);
  },
  _deleteRight() {
    if (this.cursor < this.line.length) remove(this, 0, lengthAt(this.line, this.cursor));
  },
  _deleteWordLeft() {
    if (this.cursor > 0) remove(this, wordBefore(this.line.slice(0, this.cursor)), 0);
  },
  _deleteWordRight() {
    if (this.cursor >= this.line.length) return;
    remove(this, 0, /^(?:\s+|\W+|\w+)\s*/.exec(this.line.slice(this.cursor))[0].length);
  },
  _deleteLineLeft() {
    const removed = this.line.slice(0, this.cursor);
    this._pushToKillRing(removed);
    remove(this, this.cursor, 0);
  },
  _deleteLineRight() {
    const removed = this.line.slice(this.cursor);
    this._pushToKillRing(removed);
    remove(this, 0, removed.length);
  },
  _pushToKillRing(removed) {
    if (!removed || removed === this._killRing[0]) return;
    this._killRing.unshift(removed);
    this._killRingCursor = 0;
    this._killRing.length = Math.min(this._killRing.length, MOST_KILLED);
  },
  _yank() {
    if (this._killRing.length === 0) return;
    this._yanking = true;
    this._insertString(this._killRing[this._killRingCursor]);
  },
  _yankPop() {
    if (!this._yanking || this._killRing.length < 2) return;
    const last = this._killRing[this._killRingCursor];
    this._killRingCursor = (this._killRingCursor + 1) % this._killRing.length;
    const head = this.line.slice(0, this.cursor - last.length) + this._killRing[this._killRingCursor];
    this.line = head + this.line.slice(this.cursor);
    this.cursor = head.length;
    this._refreshLine();
  },
  clearLine() {
    this._moveCursor(Infinity);
    this._writeToOutput('\r\n');
    this.line = '';
    this.cursor = 0;
    this.prevRows = 0;
  },
  _line() {
    const line = this._addHistory();
    this._undoStack = [];
    this._redoStack = [];
    this.clearLine();
    this._onLine(line);
  },
  _pushToUndoStack(text, cursor) {
    if (this._undoStack.push({ text, cursor }) > MOST_UNDONE) this._undoStack.shift();
  },
  _undo() {
    travel(this, this._undoStack, this._redoStack);
  },
  _redo() {
    travel(this, this._redoStack, this._undoStack);
  },
  _historyNext() {
    if (this.historyIndex >= 0) search(this, -1);
  },
  _historyPrev() {
    if (this.historyIndex < this.history.length && this.history.length > 0) search(this, 1);
  },
  /** Where the end of a text shows, for its rows and columns. */
  _getDisplayPos(text) {
    const { columns } = this;
    let offset = 0;
    let rows = 0;
    for (const character of withoutEscapes(text)) {
      if (character === '\n') {
        rows += Math.ceil(offset / columns) || 1;
        offset = 0;
      } else if (character === '\t') offset += this.tabSize - (offset % this.tabSize);
      else {
        const width = string_width(character);
        // A wide character doesn't fit in the last column.
        if (width === 2 && (offset + 1) % columns === 0) offset++;
        offset += width;
      }
    }
    const cols = offset % columns;
    return { cols, rows: rows + (offset - cols) / columns };
  },
  getCursorPos() {
    return this._getDisplayPos(this._prompt + this.line.slice(0, this.cursor));
  },
  _getCursorPos() {
    return this.getCursorPos();
  },
  _moveCursor(distance) {
    if (distance === 0) return;
    const before = this.getCursorPos();
    this.cursor = Math.min(Math.max(this.cursor + distance, 0), this.line.length);
    const after = this.getCursorPos();
    if (before.rows === after.rows) moveCursor(this.output, after.cols - before.cols, 0);
    else this._refreshLine();
  },
  _ttyWrite(text, pressed) {
    const previous = this._previousKey;
    const key = pressed || {};
    this._previousKey = key;
    if (!key.meta || key.name !== 'y') this._yanking = false;

    const isPlain = !key.ctrl && !key.meta;
    if ((key.name === 'up' || key.name === 'down') && isPlain && !key.shift) {
      this._substringSearch ??= this.line.slice(0, this.cursor);
    } else if (this._substringSearch !== null) {
      this._substringSearch = null;
      if (this.history.length === this.historyIndex) this.historyIndex = -1;
    }

    if (typeof key.sequence === 'string') {
      const code = key.sequence.codePointAt(0);
      if (code === 0x1f) return this._undo();
      if (code === 0x1e) return this._redo();
    }
    if (key.name === 'escape') return;
    if (key.ctrl && key.shift) {
      if (key.name === 'backspace') this._deleteLineLeft();
      else if (key.name === 'delete') this._deleteLineRight();
      return;
    }
    if (!isPlain) {
      (key.ctrl ? CONTROL : META)[key.name]?.(this);
      return;
    }
    if (key.name !== 'enter') this._sawReturnAt = 0;
    if (key.name in PLAIN) PLAIN[key.name](this);
    else if (key.name === 'tab' && typeof this.completer === 'function' && this.isCompletionEnabled) {
      this._tabComplete(previous?.name === 'tab');
    } else if (typeof text === 'string' && text) {
      const lines = text.split(LINE_ENDING);
      const last = lines.pop();
      for (const line of lines) {
        this._insertString(line);
        this._line();
      }
      this._insertString(last);
    }
  },
  [Symbol.asyncIterator]() {
    this._lines ??= linesOf(on(this, 'line', { close: ['close'], highWaterMark: 1024 }));
    return this._lines;
  },
  [Symbol.dispose]() {
    this.close();
  },
};
for (const [name, descriptor] of Object.entries(Object.getOwnPropertyDescriptors(methods))) {
  Object.defineProperty(InterfaceConstructor.prototype, name, { ...descriptor, enumerable: false });
}
for (const name of [Symbol.asyncIterator, Symbol.dispose]) {
  Object.defineProperty(InterfaceConstructor.prototype, name, {
    value: methods[name],
    writable: true,
    configurable: true,
  });
}

/** The lines, of events that have one each. */
function linesOf(events) {
  const only = async (event) => {
    const { value, done } = await event;
    return { value: value?.[0], done };
  };
  return {
    next: () => only(events.next()),
    return: () => events.return(),
    throw: (error) => events.throw(error),
    [Symbol.asyncIterator]() {
      return this;
    },
  };
}

/** Takes out what is around the cursor. */
function remove(reader, before, after) {
  reader._pushToUndoStack(reader.line, reader.cursor);
  const start = reader.cursor - before;
  reader.line = reader.line.slice(0, start) + reader.line.slice(reader.cursor + after);
  reader.cursor = start;
  reader._refreshLine();
}
