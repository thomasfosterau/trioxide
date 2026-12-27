// Assignments that take objects apart, into variables and fields.
interface Paths {
  base: string;
  assets: string;
  depth?: number;
}

function resolve(path: string): Paths {
  const base = path.split('/').slice(2).map(() => '..').join('/') || '.';
  return { base, assets: path.length > 4 ? base : '/assets' };
}

function join(path: string, { base, assets }: Paths): string {
  return path[0] === '/' ? base + path : `${assets}/${path}`;
}

function page(path: string, isRelative: boolean): string[] {
  let base = '';
  let assets = '/static';
  let depth: number | undefined;
  if (isRelative) {
    ({ base, assets, depth = 7 } = resolve(path));
  }
  const prefixed = (file: string) => join(file, { base, assets });
  return [prefixed('/a.js'), prefixed('b.css'), String(depth)];
}

class Range {
  start = 0;
  end = 0;
  #size = 0;

  set(other: { start: number; end: number }): this {
    ({ start: this.start, end: this.end } = other);
    let size;
    ({ size = this.end - this.start } = other as { size?: number });
    this.#size = size;
    return this;
  }

  get size(): number {
    return this.#size;
  }
}

/** Each property is read after the one before was assigned. */
function inTurn(): string {
  const log: string[] = [];
  let first = 'none';
  let second = 'none';
  const source = {
    get a() {
      log.push(`a ${first} ${second}`);
      return 'one';
    },
    get b() {
      log.push(`b ${first} ${second}`);
      return 'two';
    },
  };
  ({ a: first, b: second } = source);
  return [...log, first, second].join(', ');
}

function errors(value: any): string[] {
  const messages: string[] = [];
  const attempt = (run: () => void) => {
    try {
      run();
      messages.push('fine');
    } catch (error) {
      messages.push((error as Error).message);
    }
  };
  let a: any;
  let b: any;
  attempt(() => {
    ({ a } = value);
  });
  attempt(() => {
    ({ a, b } = value);
  });
  attempt(() => {
    ({ a, b = 1 } = value.inside);
  });
  attempt(() => {
    ({ x: a, y: b } = ((it: any) => it)(value));
  });
  attempt(() => {
    ({ a, b } = value as typeof value);
  });
  return [...messages, String(a), String(b)];
}

export function main(): void {
  console.log(page('/a/b/c', true), page('/a', true), page('/a', false));
  const range = new Range().set({ start: 2, end: 9 });
  console.log(range.start, range.end, range.size);
  console.log(inTurn());
  console.log(errors(null), errors(undefined), errors({ a: 1, inside: null }), errors('text'));
  let f: { name?: string } | undefined;
  let length: unknown;
  ({ f = () => 1 } = {} as { f?: () => number });
  ({ length } = 'four' as unknown as { length: number });
  console.log(f?.name, length);
  let c, d;
  const whole = ({ c, d } = { c: 1, d: 2 });
  console.log(c, d, whole);
  const [first, second = String(range.size), third = String(range.start), ...rest] = [1, undefined, null, 5];
  console.log(first, second, third, rest);
}
