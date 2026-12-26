// Async functions that programs keep in lists, fields and variables, and call with instances.

class Context {
  status = 200;
  readonly log: string[] = [];
  constructor(readonly path: string) {}
  write(text: string): this {
    this.log.push(text);
    return this;
  }
}
type Next = () => Promise<void>;
type Middleware = (context: Context, next: Next) => Promise<void>;

class App {
  private readonly stack: Middleware[] = [];
  use(it: Middleware): this {
    this.stack.push(it);
    return this;
  }
  async handle(path: string): Promise<Context> {
    const context = new Context(path);
    const run = async (index: number): Promise<void> => {
      const middleware = this.stack[index];
      if (middleware) await middleware(context, () => run(index + 1));
    };
    await run(0);
    return context;
  }
}

const pause = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 1));

async function middleware(): Promise<void> {
  let count = 0;
  const app = new App()
    .use(async (context, next) => {
      context.write('before');
      try {
        await next();
      } catch (error) {
        context.status = 500;
        context.write((error as Error).message);
      } finally {
        context.write('after');
      }
    })
    .use(async (context, next) => {
      count++;
      await pause();
      context.write(`paused ${count}`);
      await next();
    })
    // Without an `await`, but it returns a promise all the same.
    .use(async (context) => {
      if (context.path === '/bad') throw new Error('bad path');
      context.write(context.path);
    });
  const contexts = await Promise.all(['/a', '/bad', '/c'].map((path) => app.handle(path)));
  for (const it of contexts) console.log(it.status, it.log.join());
  console.log(count);
}

// Tasks that change what is passed to them and around them, and give results.
class Task {
  tries = 0;
  constructor(
    readonly name: string,
    readonly run: (task: Task, left: number, label: string) => Promise<number>,
  ) {}
}
async function tasks(): Promise<void> {
  const order: string[] = [];
  const all = [
    new Task('one', async (task, left, label) => {
      while (left > 0) {
        order.push(label + left);
        left--;
        await null;
      }
      return ++task.tries;
    }),
    new Task('two', async (task, _, label) => {
      label += '!';
      await pause();
      order.push(label);
      task = new Task('other', task.run);
      return task.tries;
    }),
    new Task('three', async () => 3),
  ];
  const results = await Promise.all(all.map((it) => it.run(it, 2, it.name)));
  console.log(results, order.join(), all[0].tries);
}

// Some of a kind are async and some aren't, so callers get a promise or a value.
type Check = (it: Context) => boolean | Promise<boolean>;
async function mixed(): Promise<void> {
  const checks: Check[] = [(it) => it.status === 200, async (it) => it.path.length > 1];
  const context = new Context('/');
  for (const check of checks) {
    const result = check(context);
    console.log(typeof result, await result);
  }
}

// They return instances, which the promises hold.
const make = {
  count: 0,
  async one(path: string): Promise<Context> {
    this.count++;
    await pause();
    return new Context(path + this.count);
  },
  two: async (path: string): Promise<Context | undefined> => (path ? new Context(path) : undefined),
};
async function instances(): Promise<void> {
  const first = await make.one('/x');
  console.log(first.write('made').log, first.path, make.count);
  console.log((await make.two('/y'))?.path, await make.two(''));
}

// Code that knows nothing of them gets objects.
async function untyped(): Promise<void> {
  const kept: { handler: (it: Context) => Promise<string> } = {
    handler: async (it) => {
      await null;
      return it.path;
    },
  };
  const any: any = kept.handler;
  console.log(await kept.handler(new Context('/k')), await any(new Context('/u')));
  console.log(any.length, any.constructor.name, any.name, any);
  console.log(await any().catch((error: Error) => error.name));
}

// A recursive one, and one that is called after what it captured is gone.
async function deep(): Promise<void> {
  const walk: { step: (left: number) => Promise<number> } = {
    step: async (left) => (left ? 1 + (await walk.step(left - 1)) : 0),
  };
  const later = ((): (() => Promise<string>) => {
    const context = new Context('/later');
    return async () => {
      await pause();
      return context.write('x').log.concat(context.path).join();
    };
  })();
  console.log(await walk.step(50), await later(), await later());
}

export async function main(): Promise<void> {
  await middleware();
  await tasks();
  await mixed();
  await instances();
  await untyped();
  await deep();
}
