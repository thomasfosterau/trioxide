// Iterators of lists that the program steps through itself are a list and an index, and the first
// element of an iterator that nothing else has comes from a loop.

function sum(numbers: number[]): number {
  const steps = numbers[Symbol.iterator]();
  let total = 0;
  for (let it = steps.next(); !it.done; it = steps.next()) total += it.value;
  return total;
}

function longest(words: readonly string[]): string {
  const steps = words.values();
  let best = '';
  while (true) {
    const { done, value } = steps.next();
    if (done) return best;
    if (value.length > best.length) best = value;
  }
}

/** Two sorted lists as one. */
function merge(a: number[], b: number[]): number[] {
  const left = a.values(),
    right = b.values();
  const out: number[] = [];
  let x: IteratorResult<number> = left.next();
  let y: IteratorResult<number> = right.next();
  while (!x.done || !y.done) {
    if (y.done || (!x.done && x.value <= y.value)) {
      out.push(x.value);
      x = left.next();
    } else {
      out.push(y.value);
      y = right.next();
    }
  }
  return out;
}

function values(words: string[]): string {
  const steps = words.values();
  let out = '';
  let word: string | undefined;
  while ((word = steps.next().value) !== undefined) out += word;
  return out;
}

/** Another function steps through the list. */
function reader(lines: string[]): () => string {
  const steps = lines.values();
  steps.next();
  return () => {
    const line = steps.next();
    return line.done ? 'end' : line.value;
  };
}

/** The variable gets another list, and the list grows while and after it is stepped through. */
function changing(numbers: number[]): string {
  const steps = numbers.values();
  const first = numbers;
  numbers = [100];
  const seen: unknown[] = [];
  seen.push(steps.next());
  first.push(3);
  seen.push(steps.next(), steps.next(), steps.next());
  first.push(4);
  seen.push(steps.next(), steps.next().value);
  return JSON.stringify(seen);
}

function heads(lists: number[][]): (() => number | undefined)[] {
  const out: (() => number | undefined)[] = [];
  for (const list of lists) {
    const steps = list.values();
    out.push(() => steps.next().value);
  }
  for (let steps = [7, 8, 9].values(), it = steps.next(); !it.done; it = steps.next()) {
    out.push(() => steps.next().value);
    if (it.value === 8) break;
  }
  return out;
}

/** What was used last is at the end. */
class Cache {
  private readonly entries = new Map<string, number>();
  constructor(private readonly size: number) {}

  set(key: string, value: number): void {
    this.entries.delete(key);
    this.entries.set(key, value);
    if (this.entries.size > this.size) {
      const oldest = this.entries.keys().next().value;
      if (oldest !== undefined) this.entries.delete(oldest);
    }
  }

  get newest(): string {
    return [...this.entries.keys()].join();
  }

  first(): string {
    const it = this.entries.entries().next();
    return it.done ? 'nothing' : `${it.value[0]}=${it.value[1]}`;
  }
}

function* closing(log: string[]): Generator<number> {
  try {
    yield 1;
  } finally {
    log.push('closed');
  }
}

export function main(): void {
  console.log(sum([]), sum([1, 2, 3]), longest([]) === '', longest(['a', 'ccc', 'bb', 'ddd']));
  console.log(merge([1, 4, 9], [2, 3, 10, 11]).join(), merge([], [1]).join());
  console.log(values(['a', 'b']), values([]) === '');
  const read = reader(['header', 'one', 'two']);
  console.log(read(), read(), read(), read());
  console.log(changing([1, 2]));
  console.log(heads([[1, 2], []]).map((it) => [it(), it()].join('-')).join(' '));

  const cache = new Cache(2);
  console.log(cache.first());
  for (const [place, key] of ['a', 'b', 'a', 'c'].entries()) cache.set(key, place);
  console.log(cache.newest, cache.first());

  const set = new Set([5, 6]);
  const next = set.values().next();
  console.log(next, set.values().filter((it) => it > 5).next().value, new Set<number>().values().next());
  const { value } = new Map([['k', 1]]).keys().next();
  console.log(value);

  // The generator isn't closed.
  const log: string[] = [];
  console.log(closing(log).next().value, log.length);
}
