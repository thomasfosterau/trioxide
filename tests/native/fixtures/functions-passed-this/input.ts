// Arrow functions that are only called and use the `this` of the function around them.

function each<T>(items: T[], visit: (item: T, index: number) => void): void {
  for (let i = 0; i < items.length; i++) visit(items[i], i);
}

function within<T>(run: () => T): T {
  depth++;
  try {
    return run();
  } finally {
    depth--;
  }
}
let depth = 0;

function kept(run: () => number): () => number {
  return run;
}

class Total {
  sum = 0;
  readonly names: string[] = [];
  constructor(readonly step: number, items: number[]) {
    each(items, (item) => {
      this.sum += item * this.step;
    });
  }
  add(items: number[]): this {
    each(items, (item, index) => {
      this.sum += item * index;
      this.names.push(`${item}@${depth}`);
    });
    return this;
  }
  nested(): number {
    return within(() => within(() => this.sum + depth) + this.step);
  }
  constant(n: number): number {
    const next = () => this.sum + n;
    n += next();
    if (n > 3) n += next();
    return n;
  }
  // Called where `this` is another.
  inside(): string {
    const own = () => this.sum;
    function other(this: unknown) {
      return `${typeof this} ${own()}`;
    }
    return other.call('text') + within(() => own());
  }
  // One of these outlives the call.
  both(): () => number {
    within(() => (this.sum += 1));
    return kept(() => this.sum);
  }
  mapped(items: number[]): number[] {
    return items.map((item) => within(() => item + this.sum));
  }
  loops(): number {
    let count = 0;
    for (let i = 0; i < 3; i++) {
      const at = () => i * this.step;
      count += at() + within(at);
    }
    return count;
  }
  async later(): Promise<number> {
    await null;
    const now = within(() => this.sum);
    await null;
    return now + within(() => this.step);
  }
  *steps(): Generator<number> {
    yield within(() => this.sum);
    yield within(() => this.step);
  }
  get half(): number {
    return within(() => this.sum / 2);
  }
  static made = 0;
  static make(): Total {
    within(() => this.made++);
    return new this(1, [this.made]);
  }
  fails(): string {
    try {
      return within(() => {
        this.sum = 1;
        throw new Error(`at ${this.sum}`);
      });
    } catch (error) {
      return (error as Error).message;
    }
  }
}

class Larger extends Total {
  own: number;
  constructor() {
    const early = () => this.step;
    let message = '';
    try {
      within(() => this.own);
    } catch (error) {
      message = (error as Error).constructor.name;
    }
    super(2, [1, 2]);
    this.own = within(() => this.sum + early());
    this.names.push(message);
  }
  override nested(): number {
    return within(() => super.nested() + this.own);
  }
}

// Not classes.
const plain = {
  value: 3,
  read() {
    return within(() => this.value);
  },
};

function sloppy(this: any): unknown {
  return within(() => this === undefined || typeof this);
}

function Old(this: any, value: number) {
  within(() => {
    this.value = value;
  });
}

export async function main() {
  const total = new Total(2, [1, 2, 3]);
  console.log(total.sum, total.add([4, 5]).sum, total.names.join());
  console.log(total.nested(), total.constant(1), total.inside());
  const read = total.both();
  total.sum = 100;
  console.log(read(), total.mapped([1, 2]).join(), total.loops(), total.half);
  console.log(await total.later(), [...total.steps()].join());
  console.log(Total.make().sum, Total.made, total.fails(), total.sum);
  const larger = new Larger();
  console.log(larger.own, larger.nested(), larger.names.join(), larger.add([7, 8]).sum);
  console.log(plain.read(), plain.read.call({ value: 'other' } as never));
  console.log(sloppy.call(undefined), sloppy.call(1), new (Old as any)(5).value);
}
