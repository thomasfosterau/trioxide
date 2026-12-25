// The escape sequences that move a terminal's cursor.

import { checkFunction, codedError, invalidArgumentValue } from 'internal/errors';

export const toColumn = (x) => `\x1b[${x + 1}G`;
export const toPosition = (x, y) => `\x1b[${y + 1};${x + 1}H`;
export const clearingLine = (direction) => (direction < 0 ? '\x1b[1K' : direction > 0 ? '\x1b[0K' : '\x1b[2K');
export const CLEAR_DOWN = '\x1b[0J';

export function moving(dx, dy) {
  let sequence = '';
  if (dx < 0) sequence += `\x1b[${-dx}D`;
  else if (dx > 0) sequence += `\x1b[${dx}C`;
  if (dy < 0) sequence += `\x1b[${-dy}A`;
  else if (dy > 0) sequence += `\x1b[${dy}B`;
  return sequence;
}

/** Writes a sequence, or only calls back if there is nothing to write or nowhere to. */
function send(stream, sequence, callback) {
  if (stream != null && sequence !== '') return stream.write(sequence, callback);
  if (typeof callback === 'function') process.nextTick(callback, null);
  return true;
}

const checkCallback = (callback) => {
  if (callback !== undefined) checkFunction(callback, 'callback');
};

export function cursorTo(stream, x, y, callback) {
  checkCallback(callback);
  let row = y;
  let done = callback;
  if (typeof y === 'function') [row, done] = [undefined, y];
  if (Number.isNaN(x)) throw invalidArgumentValue('x', x);
  if (Number.isNaN(row)) throw invalidArgumentValue('y', row);
  if (stream == null || (typeof x !== 'number' && typeof row !== 'number')) return send(null, '', done);
  if (typeof x !== 'number') {
    throw codedError(TypeError, 'ERR_INVALID_CURSOR_POS', 'Cannot set cursor row without setting its column');
  }
  return send(stream, typeof row === 'number' ? toPosition(x, row) : toColumn(x), done);
}

export function moveCursor(stream, dx, dy, callback) {
  checkCallback(callback);
  return send(stream, moving(dx, dy), callback);
}

export function clearLine(stream, direction, callback) {
  checkCallback(callback);
  return send(stream, clearingLine(direction), callback);
}

export function clearScreenDown(stream, callback) {
  checkCallback(callback);
  return send(stream, CLEAR_DOWN, callback);
}
