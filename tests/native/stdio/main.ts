// What a program does with the streams it's started with. The argument picks what.
import * as readline from 'node:readline';
import * as promises from 'node:readline/promises';
import * as tty from 'node:tty';

const { stdin, stdout } = process;

const parts: Record<string, () => unknown> = {
  async iterate() {
    let length = 0;
    for await (const chunk of stdin) length += (chunk as Buffer).length;
    console.log(length, stdin.fd, stdin.isTTY, stdin.readableEnded, stdin.destroyed);
  },
  text() {
    stdin.setEncoding('utf8');
    let text = '';
    stdin.on('data', (chunk) => (text += chunk));
    stdin.on('end', () => console.log('end', JSON.stringify(text)));
    stdin.on('close', () => console.log('close'));
  },
  readable() {
    stdin.on('readable', () => {
      for (let chunk = stdin.read(3); chunk !== null; chunk = stdin.read(3)) console.log(String(chunk));
    });
  },
  pipe() {
    stdin.pipe(stdout);
    stdin.on('end', () => console.error('ended'));
  },
  async lines() {
    for await (const line of readline.createInterface({ input: stdin })) console.log('line', line);
  },
  async ask() {
    const asking = promises.createInterface({ input: stdin, output: stdout });
    const name = await asking.question('name? ');
    const age = await asking.question('age? ');
    asking.close();
    console.log(`\n${name} is ${age}`);
  },
  // None of these waits for the end of the input.
  ignore() {
    console.log(stdin.readable, stdin.writable);
  },
  pause() {
    stdin.once('data', (chunk) => {
      console.log('got', String(chunk));
      stdin.pause();
    });
  },
  unref() {
    stdin.on('data', (chunk) => console.log('got', String(chunk)));
    (stdin as tty.ReadStream).unref();
    setTimeout(() => console.log('over'), 300);
  },
  async terminal() {
    console.log(stdin.isTTY, stdout.isTTY, stdin instanceof tty.ReadStream, stdout instanceof tty.WriteStream);
    console.log(stdout.columns, stdout.rows, stdout.getWindowSize(), stdin.isRaw, tty.isatty(0));
    const editing = readline.createInterface({ input: stdin, output: stdout, prompt: '> ', completer });
    console.log(stdin.isRaw);
    editing.on('line', (line) => {
      console.log('line', JSON.stringify(line));
      editing.prompt();
    });
    editing.on('SIGINT', () => {
      console.log('interrupted', stdin.isRaw);
      editing.close();
    });
    editing.on('close', () => console.log('closed', stdin.isRaw));
    editing.prompt();
  },
  raw() {
    stdin.setRawMode(true);
    stdin.on('data', (chunk) => {
      console.log(JSON.stringify(String(chunk)));
      if (String(chunk) === 'q') process.exit(3);
    });
    console.log('ready');
  },
  resize() {
    stdout.on('resize', () => {
      console.log('resized', stdout.columns, stdout.rows);
      stdin.pause();
    });
    stdin.resume();
    console.log('ready');
  },
};

function completer(line: string): [string[], string] {
  return [['hello', 'help'].filter((word) => word.startsWith(line)), line];
}

await parts[process.argv[2]!]!();
