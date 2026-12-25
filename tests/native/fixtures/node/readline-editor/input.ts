// The editor that `node:readline` has for lines in a terminal, with streams that act as one.
import * as readline from 'node:readline';
import { PassThrough, Writable } from 'node:stream';

class Terminal extends Writable {
  readonly isTTY = true;
  text = '';
  constructor(readonly columns: number) {
    super({ decodeStrings: false });
  }
  _write(chunk: string, _encoding: string, callback: () => void): void {
    this.text += chunk;
    callback();
  }
}

const KEYS: Record<string, string> = {
  up: '\x1b[A', down: '\x1b[B', right: '\x1b[C', left: '\x1b[D', home: '\x1b[H', end: '\x1bOF',
  delete: '\x1b[3~', wordLeft: '\x1b[1;5D', wordRight: '\x1bf', backspace: '\x7f', undo: '\x1f', redo: '\x1e',
};

async function edit(name: string, keys: string[], options: Partial<readline.ReadLineOptions> = {}, columns = 20) {
  const input = new PassThrough();
  const output = new Terminal(columns);
  const rl = readline.createInterface({ input, output, terminal: true, ...options });
  const found: string[] = [];
  rl.on('line', (line) => found.push(line));
  rl.on('close', () => found.push('(closed)'));
  rl.on('history', (history) => found.push(`history ${history.length}`));
  rl.prompt();
  for (const key of keys) {
    input.write(KEYS[key] ?? key);
    await new Promise((resolve) => setImmediate(resolve));
  }
  console.log(name, found, JSON.stringify(rl.line), rl.cursor, rl.getCursorPos());
  console.log(JSON.stringify(output.text));
  rl.close();
}

async function keypresses(): Promise<void> {
  const input = new PassThrough();
  readline.emitKeypressEvents(input);
  input.on('keypress', (text, key) => console.log(JSON.stringify(text), JSON.stringify(key)));
  const sequences = [
    'a', 'Z', '5', '.', 'é', '😀', ' ', '\t', '\r', '\n', '\b', '\x7f', '\x01', '\x1a', '\x1ba', '\x1b\x7f', '\x1b\r',
    '\x1bOP', '\x1b[15~', '\x1b[1;5C', '\x1b[1;2A', '\x1b[3;5~', '\x1b[Z', '\x1b[[A', '\x1b[a', '\x1bOc', '\x1b[2$',
    '\x1b[7^', '\x1b[200~', '\x1b[201~', '\x1b\x1b[A', '\x1bO5A', '\x1b[9z', '\x1b.', 'ab',
  ];
  for (const sequence of sequences) input.write(sequence);
  await new Promise((resolve) => setImmediate(resolve));
  input.write('\x1b');
  await new Promise((resolve) => setTimeout(resolve, 700));
}

export async function main(): Promise<void> {
  delete process.env.TERM;
  await keypresses();
  await edit('typing', ['hello', 'left', 'left', 'X', 'backspace', 'delete', 'home', '>', 'end', '<', '\r']);
  await edit('words', ['one two  three', '\x17', 'wordLeft', '\x1bd', 'wordLeft', 'wordRight', '\x1b\x7f', '\r']);
  await edit('killing', ['abc def', '\x15', 'ghi', '\x19', 'left', '\x0b', '\x19', '\x1by', '\x01', '\x05', '\r']);
  await edit('undoing', ['a', 'b', 'c', 'undo', 'undo', 'redo', 'd', '\r']);
  await edit('history', ['first\r', 'second\r', 'first\r', '  \r', 'up', 'up', 'down', 'f', 'up', 'down', 'down', '\r'], {
    removeHistoryDuplicates: true,
    historySize: 2,
  });
  await edit('searching', ['x1\r', 'y1\r', 'x2\r', 'x', 'up', 'up', 'up', 'down', '\r']);
  await edit('wrapping', ['a long line that wraps', 'home', 'Z', 'end', '界界', '\tb', 'left', '\r'], {}, 10);
  await edit('surrogates', ['a😀b', 'left', 'left', 'left', 'right', 'delete', '\r']);
  await edit('pasting', ['one\ntwo\r\nthree', '\r']);
  await edit('clearing', ['abc', '\x0c', '\x03']);
  await edit('ending', ['\x04']);
  await edit('deleting', ['ab', 'left', '\x04', '\x08', '\x04']);
  const completer = (line: string): [string[], string] => {
    const all = ['.help', '.hello', '.exit', '.error'];
    const hits = all.filter((command) => command.startsWith(line));
    return [hits.length > 0 ? hits : all, line];
  };
  await edit('completing', ['.h', '\t', '\t', '\t', 'p', '\t', '\r'], { completer }, 40);
  await edit('completing later', ['.ex', '\t', '\r'], {
    completer: (line: string, callback: (error: null, result: [string[], string]) => void) =>
      callback(null, completer(line)),
  });
  process.env.TERM = 'dumb';
  await edit('dumb', ['abc', 'left', '\r', '\x04']);
}
