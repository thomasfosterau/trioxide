// What keys were pressed, by the characters that a terminal sends.

import { StringDecoder } from 'string_decoder';

const { clearTimeout, setTimeout } = globalThis;

const kKeys = Symbol('kKeys');

export const ESCAPE_CODE_TIMEOUT = 500;

/** How many units the character before or after a position takes. */
export function lengthBefore(text, at) {
  if (at <= 0) return 0;
  return (at > 1 && text.codePointAt(at - 2) > 0xffff) || text.codePointAt(at - 1) > 0xffff ? 2 : 1;
}
export function lengthAt(text, at) {
  // Past the end, a move to the right shows that there is nothing more.
  return at < text.length && text.codePointAt(at) > 0xffff ? 2 : 1;
}

/** The names of the keys that send `ESC [` or `ESC O`, by what follows. */
const NAMES = { __proto__: null };
const DIRECTIONS = { A: 'up', B: 'down', C: 'right', D: 'left', E: 'clear', F: 'end', H: 'home' };
for (const [letter, name] of Object.entries(DIRECTIONS)) NAMES[`[${letter}`] = NAMES[`O${letter}`] = name;
for (const [index, letter] of [...'PQRS'].entries()) {
  NAMES[`[${letter}`] = NAMES[`O${letter}`] = NAMES[`[${11 + index}~`] = `f${index + 1}`;
}
for (const [index, letter] of [...'ABCDE'].entries()) NAMES[`[[${letter}`] = `f${index + 1}`;
for (const [index, code] of [15, 17, 18, 19, 20, 21, 23, 24].entries()) NAMES[`[${code}~`] = `f${index + 5}`;
const NUMBERED = ['home', 'insert', 'delete', 'end', 'pageup', 'pagedown', 'home', 'end'];
for (const [index, name] of NUMBERED.entries()) NAMES[`[${index + 1}~`] = name;
Object.assign(NAMES, {
  '[[5~': 'pageup',
  '[[6~': 'pagedown',
  '[200~': 'paste-start',
  '[201~': 'paste-end',
  '[Z': 'tab',
});

// What rxvt sends for keys with a modifier.
const SHIFTED = { __proto__: null, '[Z': 'tab' };
const CONTROLLED = { __proto__: null };
for (const letter of 'abcde') {
  SHIFTED[`[${letter}`] = CONTROLLED[`O${letter}`] = DIRECTIONS[letter.toUpperCase()];
}
for (const number of [2, 3, 5, 6, 7, 8]) {
  SHIFTED[`[${number}$`] = CONTROLLED[`[${number}^`] = NUMBERED[number - 1];
}

const isDigit = (character) => character >= '0' && character <= '9';

/** Gets characters one by one, and tells of each key once it has all of its characters. */
function* readKeys(stream) {
  for (;;) {
    let character = yield;
    let sequence = character;
    let isEscaped = false;
    const next = function* () {
      character = yield;
      sequence += character;
    };
    const key = { sequence: null, name: undefined, ctrl: false, meta: false, shift: false };

    if (character === '\x1b') {
      isEscaped = true;
      yield* next();
      if (character === '\x1b') yield* next();
    }

    if (isEscaped && (character === 'O' || character === '[')) {
      let code = character;
      let modifier = 0;
      if (character === 'O') {
        yield* next();
        if (isDigit(character)) {
          modifier = character - 1;
          yield* next();
        }
        code += character;
      } else {
        yield* next();
        if (character === '[') {
          code += character;
          yield* next();
        }
        const start = sequence.length - 1;
        for (let digits = 0; digits < 3 && isDigit(character); digits++) yield* next();
        if (character === ';') {
          yield* next();
          if (isDigit(character)) yield* next();
        }
        const command = sequence.slice(start);
        const numbered = /^(?:(\d\d?)(?:;(\d))?([~^$])|(\d{3}~))$/.exec(command);
        const lettered = /^((\d;)?(\d))?([A-Za-z])$/.exec(command);
        if (numbered?.[4]) code += numbered[4];
        else if (numbered) {
          code += numbered[1] + numbered[3];
          modifier = (numbered[2] || 1) - 1;
        } else if (lettered) {
          code += lettered[4];
          modifier = (lettered[3] || 1) - 1;
        } else code += command;
      }
      key.ctrl = Boolean(modifier & 4) || code in CONTROLLED;
      key.meta = Boolean(modifier & 10);
      key.shift = Boolean(modifier & 1) || code in SHIFTED;
      key.code = code;
      key.name = NAMES[code] ?? SHIFTED[code] ?? CONTROLLED[code] ?? 'undefined';
    } else {
      const names = { __proto__: null, '\r': 'return', '\n': 'enter', '\t': 'tab', ' ': 'space' };
      Object.assign(names, { '\b': 'backspace', '\x7f': 'backspace', '\x1b': 'escape' });
      if (character in names) {
        key.name = names[character];
        key.meta = isEscaped;
      } else if (!isEscaped && character <= '\x1a') {
        key.name = String.fromCharCode(character.charCodeAt() + 96);
        key.ctrl = true;
      } else if (/^[0-9A-Za-z]$/.test(character)) {
        key.name = character.toLowerCase();
        key.shift = character >= 'A' && character <= 'Z';
        key.meta = isEscaped;
      } else if (isEscaped) {
        // Nothing followed the escape in time.
        if (character === '') key.name = 'escape';
        key.meta = true;
      }
    }

    key.sequence = sequence;
    if (sequence !== '' && (key.name !== undefined || isEscaped)) {
      stream.emit('keypress', isEscaped ? undefined : sequence, key);
    } else if (lengthAt(sequence, 0) === sequence.length) stream.emit('keypress', sequence, key);
  }
}

/** Makes a stream emit `keypress` while something listens to that. */
export function emitKeypressEvents(stream, reader = {}) {
  if (stream[kKeys]) return;
  const decoder = new StringDecoder('utf8');
  const start = () => {
    stream[kKeys] = readKeys(stream);
    stream[kKeys].next();
  };
  start();
  const { escapeCodeTimeout = ESCAPE_CODE_TIMEOUT } = reader;
  let timer;

  const onData = (data) => {
    if (stream.listenerCount('keypress') === 0) {
      stream.removeListener('data', onData);
      stream.on('newListener', onNewListener);
      return;
    }
    const text = decoder.write(data);
    if (text === '') return;
    clearTimeout(timer);
    reader._sawKeyPress = lengthAt(text, 0) === text.length;
    // Only a tab that was typed completes, not one in the middle of what was pasted.
    reader.isCompletionEnabled = false;
    let length = 0;
    for (const character of text) {
      length += character.length;
      const isLast = length === text.length;
      if (isLast) reader.isCompletionEnabled = true;
      try {
        stream[kKeys].next(character);
        if (isLast && character === '\x1b') {
          timer = setTimeout(() => stream[kKeys].next(''), escapeCodeTimeout);
        }
      } catch (error) {
        start();
        throw error;
      }
    }
  };
  const onNewListener = (event) => {
    if (event !== 'keypress') return;
    stream.on('data', onData);
    stream.removeListener('newListener', onNewListener);
  };
  if (stream.listenerCount('keypress') > 0) stream.on('data', onData);
  else stream.on('newListener', onNewListener);
}
