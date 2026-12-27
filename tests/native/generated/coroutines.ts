// Generators, async functions, async iteration and top-level `await`.

function* count(limit: number) {
  for (let index = 0; index < limit; index++) {
    const skip: number | undefined = yield index;
    index += skip ?? 0;
  }
  return 'done';
}

async function* delayed(values: Iterable<number>) {
  for (const value of values) yield await Promise.resolve(value * 2);
}

const collect = async () => {
  const all = [];
  for await (const value of delayed(count(3))) all.push(value);
  return all;
};

async function half(value: number): Promise<number> {
  await null;
  return value / 2;
}

async function together() {
  const [first, second] = await Promise.all([half(1), half(2)]);
  return first + second;
}

async function halves(values: number[]) {
  const all = await Promise.all(values.map((value) => half(value)));
  const sums = await Promise.all(values.map(async (value) => (await half(value)) + all.length));
  return sums.length;
}

async function later() {
  const first = half(3);
  const second = half(4);
  return (await first) + (await second);
}

class Box {
  constructor(readonly value: number) {}
}

async function* boxed(values: number[]) {
  for (const value of values) yield new Box(value);
}

async function* pages(count: number) {
  for (let page = 0; page < count; page++) yield* [new Box(page), new Box(page + 1)];
  yield* boxed([count]);
}

async function boxes() {
  let sum = 0;
  for await (const box of boxed([1, 2])) sum += box.value;
  for await (const box of pages(2)) sum += box.value;
  return sum;
}

function waits(delay: number): Promise<number> {
  return new Promise((resolve, reject) => {
    if (delay < 0) reject(new RangeError('delay'));
    setTimeout(() => resolve(delay), delay);
  });
}

function named(value: number, names: string[]) {
  return half(value).then((it) => names[it]).catch(() => 'none').finally(() => names.push('done'));
}

function both(value: number) {
  return Promise.all([half(value), half(value + 1)]);
}

function again(value: number) {
  const same = () => value;
  return half(same());
}

async function returned(values: number[]) {
  if (values.length > 1) return Promise.all(values.map((value) => half(value)));
  return both(1);
}

async function passed() {
  const [first] = await both(1);
  return first + (await again(2)) + (await returned([1, 2])).length;
}

console.log(await passed(), await waits(1), await named(2, ['a', 'b']), await collect(), await together(), await halves([1, 2]), await later(), await boxes());
