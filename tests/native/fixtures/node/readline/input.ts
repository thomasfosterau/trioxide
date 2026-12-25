// `node:readline` over streams that aren't terminals.
import * as readline from 'node:readline';
import * as promises from 'node:readline/promises';
import { EventEmitter, addAbortListener, once } from 'node:events';
import { PassThrough, Readable, Writable } from 'node:stream';
import { promisify } from 'node:util';

function collector(): Writable & { text: string } {
  const stream = new Writable({
    write(chunk, _encoding, callback) {
      stream.text += chunk;
      callback();
    },
  }) as Writable & { text: string };
  stream.text = '';
  return stream;
}

async function lines(): Promise<void> {
  const parts = ['one\ntwo\r', '\nthree\rfour\n\n', 'caf', Buffer.from([0xc3]), Buffer.from([0xa9]), '\nlast'];
  const rl = readline.createInterface({ input: Readable.from(parts), crlfDelay: Infinity });
  const found: string[] = [];
  rl.on('line', (line) => found.push(line));
  rl.on('close', () => found.push('closed'));
  await once(rl, 'close');
  console.log(found, rl.terminal, rl.line, rl instanceof EventEmitter);
}

async function iteration(): Promise<void> {
  const rl = readline.createInterface({ input: Readable.from(['a\nb\n', 'c\nd']) });
  for await (const line of rl) console.log('line', line);
  const other = promises.createInterface({ input: Readable.from(['x\ny\nz\n']) });
  for await (const line of other) {
    console.log('line', line);
    if (line === 'y') break;
  }
  other.close();
}

async function questions(): Promise<void> {
  const input = new PassThrough();
  const output = collector();
  const rl = readline.createInterface({ input, output, prompt: '$ ' });
  rl.on('line', (line) => console.log('other', line));
  rl.question('name? ', (answer) => {
    console.log('answer', answer);
    rl.prompt();
  });
  input.write('Ada\nmore\n');
  await new Promise((resolve) => setImmediate(resolve));
  const ask = promisify(rl.question).bind(rl) as (query: string) => Promise<string>;
  const asked = ask('age? ');
  input.write('36\n');
  console.log(await asked, rl.getPrompt());
  rl.on('pause', () => console.log('pause'));
  rl.on('resume', () => console.log('resume'));
  rl.pause();
  rl.pause();
  rl.resume();
  rl.write('typed\n');
  rl.close();
  rl.close();
  try {
    rl.question('again? ', () => {});
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
  }
  console.log(JSON.stringify(output.text));
}

async function promised(): Promise<void> {
  const input = new PassThrough();
  const output = collector();
  const rl = promises.createInterface({ input, output });
  const first = rl.question('1? ');
  input.write('one\n');
  console.log(await first);
  const controller = new AbortController();
  const second = rl.question('2? ', { signal: controller.signal });
  controller.abort();
  await second.catch((error) => console.log(error.name, error.code, error.message));
  await rl.question('3? ', { signal: AbortSignal.abort() }).catch((error) => console.log(error.name));
  rl.close();
  console.log(JSON.stringify(output.text));

  const actions = new promises.Readline(output);
  output.text = '';
  await actions.cursorTo(3).cursorTo(1, 2).moveCursor(-1, 2).clearLine(-1).clearLine(0).clearLine(1).commit();
  await actions.clearScreenDown().rollback().commit();
  console.log(JSON.stringify(output.text));
  for (const wrong of [() => actions.clearLine(2 as 1), () => new promises.Readline({} as Writable)]) {
    try {
      wrong();
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }
}

function cursor(): void {
  const output = collector();
  const done = (): void => console.log('done');
  console.log(readline.cursorTo(output, 4), readline.cursorTo(output, 4, 5), readline.cursorTo(output, 1, done));
  console.log(readline.moveCursor(output, 2, -3), readline.moveCursor(output, 0, 0, done));
  readline.clearLine(output, -1);
  readline.clearLine(output, 0);
  readline.clearLine(output, 1);
  readline.clearScreenDown(output, done);
  console.log(JSON.stringify(output.text));
  const wrong = [
    () => readline.cursorTo(output, NaN),
    () => readline.cursorTo(output, 'a' as unknown as number, 1),
    () => readline.clearLine(output, 0, 'x' as unknown as () => void),
    () => readline.createInterface({ input: new PassThrough(), completer: 1 as never }),
    () => readline.createInterface({ input: new PassThrough(), historySize: -1 }),
    () => readline.createInterface({ input: new PassThrough(), tabSize: 0 }),
    () => readline.createInterface({ input: new PassThrough(), history: 1 as never }),
  ];
  for (const attempt of wrong) {
    try {
      attempt();
    } catch (error) {
      console.log((error as Error).name, (error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }
}

async function signals(): Promise<void> {
  const controller = new AbortController();
  const rl = readline.createInterface({ input: new PassThrough(), signal: controller.signal });
  const closed = once(rl, 'close');
  controller.abort();
  await closed;
  console.log('closed by the signal');
  const listening = addAbortListener(AbortSignal.abort(), () => console.log('was aborted'));
  console.log(typeof listening[Symbol.dispose]);
  const other = new AbortController();
  addAbortListener(other.signal, () => console.log('never'))[Symbol.dispose]();
  other.abort();
  await null;
}

export async function main(): Promise<void> {
  await lines();
  await iteration();
  await questions();
  await promised();
  cursor();
  await signals();
}
