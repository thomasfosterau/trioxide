// Classes with members that well-known symbols name are structs, whose objects have these.
class Range {
  constructor(
    readonly from: number,
    readonly to: number,
  ) {}
  get size(): number {
    return this.to - this.from;
  }
  *[Symbol.iterator](): Generator<number> {
    for (let at = this.from; at < this.to; at++) yield at;
  }
  get [Symbol.toStringTag](): string {
    return `Range of ${this.size}`;
  }
}

class Money {
  #cents: number;
  constructor(cents: number) {
    this.#cents = cents;
  }
  [Symbol.toPrimitive](hint: string): string | number {
    return hint === "number" ? this.#cents : `${this.#cents / 100} (${hint})`;
  }
  // Nothing calls it, as the method above comes first.
  toString(): string {
    return "money";
  }
  add(other: Money): Money {
    return new Money(this.#cents + other.#cents);
  }
}

class Euro extends Money {
  override [Symbol.toPrimitive](hint: string): string | number {
    const value = super[Symbol.toPrimitive](hint);
    return typeof value === "number" ? value : `€${value}`;
  }
}

class Tagged extends Range {
  override get [Symbol.toStringTag](): string {
    return "Tagged";
  }
}

const log: string[] = [];

class Lock {
  static held = 0;
  constructor(readonly name: string) {
    Lock.held++;
  }
  rename(suffix: string): string {
    return this.name + suffix;
  }
  [Symbol.dispose](): void {
    Lock.held--;
    log.push(`free ${this.name}`);
  }
}

class Connection {
  constructor(readonly name: string) {}
  async [Symbol.asyncDispose](): Promise<void> {
    await null;
    log.push(`close ${this.name}`);
  }
}

export async function main() {
  const range = new Range(1, 4);
  let sum = 0;
  for (const it of range) sum += it;
  console.log(sum, [...range].join(), range.size);
  console.log(Object.prototype.toString.call(range), `${range}`, String(new Tagged(0, 1)));
  console.log((range as any)[Symbol.toStringTag], range[Symbol.toStringTag]);

  const money = new Money(150).add(new Money(100));
  console.log(`${money}`, +(money as any), (money as any) + "!", (money as any) > 249);
  console.log(String(new Euro(5)), money[Symbol.toPrimitive]("number"), money.toString());
  console.log([new Euro(100), money].map((it) => `${it}`).join());

  const lock = new Lock("own");
  console.log(lock.rename("!"), Lock.held);
  lock[Symbol.dispose]();
  await new Connection("a")[Symbol.asyncDispose]();
  console.log(Lock.held, log.join());
  for (const it of [range, money, lock]) {
    const symbols = Object.getOwnPropertySymbols(it).length;
    console.log(Object.keys(it).join(), symbols, Symbol.toStringTag in it, Symbol.dispose in it);
  }
}
