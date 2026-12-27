// Functions that only return the promise of an async one, as `() => dispatch(i + 1)` does, run that
// as part of the caller that awaits them. The order of jobs has to stay the same.
import { AsyncLocalStorage } from 'node:async_hooks';

type Context = { path: string; steps: string[]; count: number };
type Next = () => Promise<void>;
type Middleware = (context: Context, next: Next) => Promise<void>;

let jobs = 0;

async function count(): Promise<void> {
  for (let i = 0; i < 60; i++) {
    await null;
    jobs++;
  }
}

async function timed(name: string, run: () => Promise<string>): Promise<void> {
  const counting = count();
  const before = jobs;
  let result: string;
  try {
    result = await run();
  } catch (error) {
    result = `threw ${(error as Error).message}`;
  }
  console.log(name, result, jobs - before);
  await counting;
}

const start = (path: string): Context => ({ path, steps: [], count: 0 });

// A method that a function calls for the next one.
class App {
  readonly #all: Middleware[] = [];

  use(middleware: Middleware): this {
    this.#all.push(middleware);
    return this;
  }

  async handle(path: string): Promise<string> {
    const context = start(path);
    await this.#run(context, 0);
    return context.steps.join(' ');
  }

  async #run(context: Context, index: number): Promise<void> {
    const middleware = this.#all[index];
    if (middleware) await middleware(context, () => this.#run(context, index + 1));
    else context.steps.push('end');
  }
}

// A function inside another that is declared after its first call and changes a variable there.
type Handler = (context: Context, next: Next) => Promise<void>;

function compose(handlers: Handler[]): (context: Context) => Promise<void> {
  return (context) => {
    let last = -1;
    return dispatch(0);
    async function dispatch(index: number): Promise<void> {
      if (index <= last) throw new Error('next() called twice');
      last = index;
      const handler = handlers[index];
      if (handler) await handler(context, () => dispatch(index + 1));
      context.steps.push(`left ${index}`);
    }
  };
}

// The same with results that have a type.
type Request = { id: number };
type Answer = { status: number; body: string };
type Layer = (request: Request, next: () => Promise<Answer>) => Promise<Answer>;

async function serve(layers: Layer[], request: Request, index: number): Promise<Answer> {
  const layer = layers[index];
  if (!layer) return { status: request.id < 0 ? 404 : 200, body: `item ${request.id}` };
  return layer(request, () => serve(layers, request, index + 1));
}

type Size = (texts: string[], next: () => Promise<number>) => Promise<number>;

async function measure(sizes: Size[], texts: string[], index: number): Promise<number> {
  const size = sizes[index];
  return size ? await size(texts, () => measure(sizes, texts, index + 1)) : 0;
}

// It has nothing to wait for.
async function shout(text: string): Promise<string> {
  if (text === '') throw new Error('empty');
  return text.toUpperCase();
}

async function twice(get: () => Promise<string>): Promise<string> {
  return (await get()) + (await get());
}

const storage = new AsyncLocalStorage<string>();

export async function main(): Promise<void> {
  const app = new App()
    .use(async (context, next) => {
      context.steps.push('in');
      await next();
      context.steps.push('out');
    })
    .use(async (context, next) => {
      if (context.path === '/twice') await next();
      if (context.path === '/together') await Promise.all([next(), next()]);
      if (context.path === '/late') {
        const later = next();
        context.steps.push('started');
        await later;
      } else if (context.path === '/dropped') {
        void next();
      } else if (context.path !== '/stop') {
        await next();
      }
    })
    .use(async (context, next) => {
      if (context.path === '/wait') await new Promise<void>((resolve) => setTimeout(resolve, 1));
      if (context.path === '/throw') throw new Error('no');
      context.count++;
      context.steps.push(`${context.count}`, storage.getStore() ?? 'none');
      await next();
    });
  for (const path of ['/', '/twice', '/together', '/late', '/dropped', '/stop', '/throw']) {
    await timed(path, () => app.handle(path));
  }
  await timed('stored', () => storage.run('stored', () => app.handle('/')));
  console.log(await app.handle('/wait'));

  const guarded: Handler = async (context, next) => {
    try {
      await next();
    } catch (error) {
      context.steps.push((error as Error).message);
    } finally {
      context.steps.push('finally');
    }
  };
  const once: Handler = async (context, next) => {
    context.count++;
    await next();
  };
  const again: Handler = async (_, next) => {
    await next();
    await next();
  };
  const run = async (...handlers: Handler[]): Promise<string> => {
    const context = start('');
    await compose(handlers)(context);
    return `${context.count} ${context.steps.join(', ')}`;
  };
  await timed('composed', () => run(once, guarded, once));
  await timed('called twice', () => run(guarded, again, once));
  await timed('not caught', () => run(once, again));
  await timed('none', () => run());

  const layers: Layer[] = [
    async (request, next) => {
      const answer = await next();
      return { status: answer.status, body: `<${answer.body}> ${request.id}` };
    },
    async (request, next) => (request.id === 0 ? { status: 400, body: 'zero' } : next()),
    async (_, next) => {
      const first = await next();
      return first.status === 404 ? first : await next();
    },
  ];
  for (const id of [1, 0, -1]) {
    await timed(`answer ${id}`, async () => {
      const answer = await serve(layers, { id }, 0);
      return `${answer.status} ${answer.body}`;
    });
  }
  const sizes: Size[] = [
    async (texts, next) => texts.length + (await next()),
    async (texts, next) => (texts[0] ?? '').length * 10 + (await next()),
  ];
  await timed('size', async () => `${await measure(sizes, ['abc', 'd'], 0)}`);
  await timed('shout', () => twice(() => shout('a')));
  await timed('shout nothing', () => twice(() => shout('')));

  // Many inside each other.
  const deep = new App();
  for (let i = 0; i < 2_000; i++) {
    deep.use(async (context, next) => {
      if (i % 500 === 0) await null;
      context.count++;
      await next();
    });
  }
  console.log((await deep.handle('')).length);
}
