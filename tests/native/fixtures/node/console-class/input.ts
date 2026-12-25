// `console.Console`, and what `node:console` exports.
import own, { Console, log } from 'node:console';
import { Writable } from 'node:stream';

class Text extends Writable {
  text = '';
  _write(chunk: Buffer, _encoding: string, callback: () => void): void {
    this.text += chunk;
    callback();
  }
}

export function main(): void {
  log(own === console, Console === console.Console, console instanceof Console, {} instanceof Console);
  const stdout = new Text();
  const stderr = new Text();
  const logger = new Console({ stdout, stderr, groupIndentation: 3 });
  logger.log('a %s', 1, { b: [1, 2] });
  logger.info();
  logger.debug('text');
  logger.warn('warned %d', 5);
  logger.error('error', { a: 1 });
  logger.group('group', 1);
  logger.log('two\nlines');
  logger.groupCollapsed();
  logger.log('deeper');
  logger.groupEnd();
  logger.groupEnd();
  logger.groupEnd();
  logger.dir({ a: { b: { c: { d: 1 } } } }, { depth: 0 });
  logger.count();
  logger.count('x');
  logger.count();
  logger.countReset();
  logger.count();
  logger.assert(true, 'no');
  logger.assert(false);
  logger.assert(false, 'because %s', 'x');
  logger.assert(false, { a: 1 });
  logger.table([{ a: 1, b: 'x' }, { a: 2, c: true }]);
  logger.table([{ a: 1, b: 'x' }, { a: 2, c: true }], ['b']);
  logger.table(new Map([['k', 1]]));
  logger.table(5);
  logger.time('t');
  logger.timeLog('t', 'extra', 1);
  logger.timeEnd('t');
  logger.clear();
  const { log: detached } = logger;
  detached('detached');
  console.log(stdout.text.replace(/\d+(\.\d+)?ms/g, 'TIME'));
  console.log(stderr.text);

  const one = new Text();
  const colored = new Console({ stdout: one, colorMode: true });
  colored.log({ a: 1, b: 'x' });
  colored.error([null]);
  new Console({ stdout: one, inspectOptions: { depth: 0, colors: false } }).log({ a: { b: 1 } });
  Console(one).log('called');
  console.log(JSON.stringify(one.text));

  const wrong = [
    () => new Console({} as never),
    () => new Console(one, {} as never),
    () => new Console({ stdout: one, colorMode: 1 as never }),
    () => new Console({ stdout: one, groupIndentation: -1 }),
    () => new Console({ stdout: one, colorMode: true, inspectOptions: { colors: true } }),
    () => logger.table([], 1 as never),
  ];
  for (const attempt of wrong) {
    try {
      attempt();
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }
}
