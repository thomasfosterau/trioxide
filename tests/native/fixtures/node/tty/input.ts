// `node:tty` and the program's own streams, where nothing is a terminal.
import * as fs from 'node:fs';
import * as tty from 'node:tty';
import { Writable } from 'node:stream';

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(name, code, message);
  }
}

export async function main(): Promise<void> {
  for (const fd of [0.5, -1, 1, 999, 'x'] as number[]) console.log(fd, tty.isatty(fd));
  const file = fs.openSync('/dev/null', 'r');
  attempt(() => new tty.ReadStream(-1));
  attempt(() => new tty.WriteStream(1.5));
  attempt(() => new tty.ReadStream(file));
  attempt(() => new tty.WriteStream(file));

  const { getColorDepth, hasColors } = tty.WriteStream.prototype;
  const environments: Record<string, string>[] = [
    {}, { TERM: 'xterm' }, { TERM: 'xterm-256color' }, { TERM: 'dumb' }, { TERM: 'rxvt-unicode-24bit' }, { TERM: 'st' },
    { TERM: 'my-truecolor' }, { TERM: 'unknown' }, { COLORTERM: 'truecolor' }, { COLORTERM: '1' }, { NO_COLOR: '1' },
    { NODE_DISABLE_COLORS: '1' }, { TMUX: '1' }, { CI: '1' }, { CI: '1', TRAVIS: '1' }, { CI: '1', GITHUB_ACTIONS: '1' },
    { CI: '1', CI_NAME: 'codeship' }, { TF_BUILD: '1', AGENT_NAME: 'x' }, { TEAMCITY_VERSION: '9.1.0' },
    { TEAMCITY_VERSION: '8.0' }, { TERM_PROGRAM: 'iTerm.app' }, { TERM_PROGRAM: 'iTerm.app', TERM_PROGRAM_VERSION: '3.1' },
    { TERM_PROGRAM: 'Apple_Terminal' }, { TERM_PROGRAM: 'HyperTerm' }, { FORCE_COLOR: '0' }, { FORCE_COLOR: '' },
    { FORCE_COLOR: '2' }, { FORCE_COLOR: '3' },
  ];
  for (const env of environments) {
    console.log(env, getColorDepth(env), hasColors(256, env), (hasColors as (env: object) => boolean)(env));
  }
  attempt(() => hasColors(1));

  const { stdout, stderr } = process;
  console.log(stdout instanceof Writable, stdout.fd, stderr.fd, stdout.isTTY, stdout.columns, stdout.writable);
  await new Promise<void>((resolve) => {
    console.log('before');
    stdout.write('written ');
    stdout.write(Buffer.from('as bytes\n'), () => {
      stdout.write('dGhlbg==', 'base64', () => stdout.write('\n', () => resolve()));
    });
    console.log('after');
  });
  const original = stdout.write;
  const seen: string[] = [];
  stdout.write = ((text: string) => seen.push(text) > 0) as typeof stdout.write;
  console.log('caught', 1);
  process.stdout.write('too');
  stdout.write = original;
  console.log(seen);
  stdout.on('finish', () => console.log('finished'));
}
