// Properties of what a `catch` caught, read without `instanceof`.
import { ParseError, check } from './errors.js';

const print = (...values: unknown[]): void => console.log(...values);

class Failure extends Error {
  constructor(
    message: string | undefined,
    readonly code: string,
  ) {
    super(message);
  }
}

class Timeout extends Failure {
  readonly after: number;
  tries = 1;

  constructor(after: number) {
    super(undefined, 'TIMEOUT');
    this.after = after;
  }
}

// Also has a `line`, and is no error.
class Stop {
  constructor(readonly line: string) {}
}

const things: (() => unknown)[] = [
  () => check(''),
  () => check('!x'),
  () => check('fine'),
  () => {
    throw new Failure('failed', 'FAILED');
  },
  () => {
    throw new Timeout(20);
  },
  () => {
    throw new Stop('there');
  },
  () => {
    throw 'text';
  },
  () => {
    throw { line: 7, code: null, message: ['no', 'text'] };
  },
  () => (null as unknown as string[]).length,
];

function claimed(run: () => unknown): unknown {
  try {
    return run();
  } catch (e) {
    return [(e as ParseError).line, (e as ParseError).token, (e as Error).message].join();
  }
}

function anyway(run: () => unknown): unknown {
  try {
    return run();
  } catch (error: any) {
    if (error.code === 'TIMEOUT') return `timeout after ${error.after}, ${error.tries}`;
    return `${error.name} ${error.code} ${typeof error.after}`;
  }
}

function renamed(run: () => unknown): unknown {
  try {
    return run();
  } catch (e) {
    const error = e as Failure;
    const later = () => `${error.code} ${String(error.message).length}`;
    return later();
  }
}

// What the objects show already, or got since.
function changed(run: () => unknown): string {
  try {
    run();
  } catch (e) {
    const before = Object.keys(e as object).join();
    if (typeof e === 'object') (e as Error).message = `changed ${(e as Error).message}`;
    return `${before}: ${(e as Error).message} ${(e as Error).message.startsWith('changed')}`;
  }
  return '';
}

export async function main(): Promise<string> {
  for (const run of things) print(claimed(run), '|', anyway(run), '|', renamed(run));
  for (const run of things.slice(0, 5)) print(changed(run));
  try {
    await Promise.reject(new ParseError('later', 3));
  } catch (e) {
    print((e as ParseError).line, (e as ParseError).message);
  }
  let total = 0;
  for (let i = 0; i < 100; i++) {
    try {
      check(i % 3 === 0 ? '' : '!');
    } catch (e) {
      total += (e as ParseError).line;
    }
  }
  try {
    try {
      throw null;
    } catch (e) {
      print((e as Error).message);
    }
  } catch (e) {
    print((e as Error).message);
  }
  return `${total}`;
}
