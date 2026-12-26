// Emitters that handle the rejections of async listeners, which are called with `error`.
import { EventEmitter } from 'node:events';

class Source extends EventEmitter {
  handled = 0;
  constructor(readonly name: string) {
    super({ captureRejections: true });
  }
  handle(): number {
    return ++this.handled;
  }
}
// It passes its argument on.
class Passing extends EventEmitter {
  runs = 0;
  run(): number {
    this.emit('run', ++this.runs);
    return this.runs;
  }
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 5));

export async function main(): Promise<void> {
  const source = new Source('s');
  source.handle();
  source.on('x', async (value: number, text: string) => {
    console.log('x', value, text);
    throw new Error(`no ${value}`);
  });
  source.on('error', (error: Error) => console.log('error', error.message, source.handled));
  console.log(source.emit('x', 1, 'a'));
  await settled();
  source.on('x', async (value: number) => {
    throw new Error(`second ${value}`);
  });
  source.emit('x', 2, 'b');
  await settled();
  console.log(source);

  const passing = new Passing({ captureRejections: true });
  passing.on('error', (error: Error) => console.log('passed', error.message));
  passing.on('run', async (count: number) => {
    throw new Error(`run ${count}`);
  });
  console.log(passing.run());
  await settled();
  try {
    new Passing({ captureRejections: 1 as never });
  } catch (error) {
    console.log((error as Error).message);
  }

  const own = new EventEmitter({ captureRejections: true });
  (own as unknown as Record<symbol, unknown>)[Symbol.for('nodejs.rejection')] = (...all: unknown[]) =>
    console.log(all.length, all[1], all.slice(2));
  own.on('y', async () => {
    throw 1;
  });
  own.emit('y', 5, 6);
  await settled();

  EventEmitter.captureRejections = true;
  const early = new Passing();
  EventEmitter.captureRejections = false;
  const late = new Passing();
  for (const it of [early, late]) console.log(it);
}
