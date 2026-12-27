// Async functions that call themselves and wait: each goes on with its own variables, in the order
// that the specification gives.

interface Tree {
  name: string;
  children: Tree[];
}

const log: string[] = [];

function tree(name: string, depth: number): Tree {
  const children = depth === 0 ? [] : [0, 1].map((index) => tree(`${name}${index}`, depth - 1));
  return { name, children };
}

async function size(of: Tree): Promise<number> {
  let sum = 1;
  for (const child of of.children) sum += await size(child);
  await null;
  log.push(of.name);
  return sum;
}

/** The arguments of each call are its own, and what it returns is a promise or not. */
async function text(depth: number, names: string[]): Promise<string | undefined> {
  if (depth === 0) return undefined;
  const own = [...names, String(depth)];
  const inner = await text(depth - 1, own);
  await Promise.resolve();
  if (depth % 2 === 0) return Promise.resolve(`${own.length}${inner}`) as unknown as string;
  return `${own.join('')}${inner}`;
}

async function even(n: number): Promise<boolean> {
  return n === 0 ? true : !(await odd(n));
}

async function odd(n: number): Promise<boolean> {
  try {
    await null;
    return !(await even(n - 1)) === false ? (await even(n - 1)) : false;
  } finally {
    log.push(`odd ${n}`);
  }
}

async function fails(depth: number): Promise<number> {
  if (depth === 0) {
    await null;
    throw new Error('innermost');
  }
  try {
    return (await fails(depth - 1)) + 1;
  } catch (error) {
    if (depth === 3) return depth;
    throw error;
  }
}

async function deep(depth: number): Promise<number> {
  if (depth > 0) return (await deep(depth - 1)) + 1;
  for (let i = 0; i < 500; i++) await null;
  return 0;
}

async function* walk(of: Tree): AsyncGenerator<string> {
  yield of.name;
  for (const child of of.children) yield* walk(child);
}

export async function main() {
  const others = (async () => {
    for (let i = 0; i < 12; i++) {
      await null;
      log.push(`tick ${i}`);
    }
  })();
  console.log(await size(tree('t', 2)), await text(5, ['a']), await even(3));
  console.log(await fails(5));
  await fails(2).catch((error: Error) => console.log(error.message));
  console.log(await deep(2000), (await Promise.all([deep(3), deep(4)])).join());
  const names: string[] = [];
  for await (const name of walk(tree('w', 2))) names.push(name);
  console.log(names.join());
  await others;
  console.log(log.join());
}
