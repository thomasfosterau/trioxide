// Private fields and methods of classes that are Rust structs, and of some that can't be.

function attempt(run: () => unknown): void {
  try {
    console.log('returned', run());
  } catch (error) {
    console.log(String(error));
  }
}

class Account {
  #balance = 0;
  #history: Entry | null = null;
  #limit;
  balance = 'public';
  constructor(limit: number) {
    this.#limit = limit;
  }
  #add(amount: number): number {
    this.#history = new Entry(amount, this.#history);
    return (this.#balance += amount);
  }
  #isOver(): boolean {
    return this.#balance > this.#limit;
  }
  deposit(amount: number): number {
    if (this.#isOver()) return -1;
    return this.#add(amount);
  }
  bump(): number {
    this.#balance++;
    return this.#balance--;
  }
  last(): Entry | null {
    return this.#history;
  }
  of(account: Account | undefined): number {
    return account!.#balance;
  }
}

class Entry {
  readonly #amount: number;
  #next: Entry | null;
  constructor(amount: number, next: Entry | null) {
    this.#amount = amount;
    this.#next = next;
  }
  total(): number {
    return this.#amount + (this.#next?.total() ?? 0);
  }
  second(): number | undefined {
    return this.#next?.#amount;
  }
  is(other: Entry | null): boolean {
    return this === other || this.#next === other;
  }
}

// Errors where there is no object.
class Box {
  #value = 1;
  #more: Box | undefined;
  #get(): number {
    return this.#value;
  }
  read(other: Box | undefined): number {
    return other!.#value;
  }
  write(other: Box | undefined): void {
    other!.#value = 2;
  }
  update(other: Box | null): void {
    other!.#value++;
  }
  call(other: Box | undefined): number {
    return other!.#get();
  }
  maybe(other: Box | undefined): number | undefined {
    return other?.#get();
  }
  fill(): number {
    this.#more ??= new Box();
    this.#more.#value += 5;
    this.#more.#more = this;
    return this.#more.#value + this.#more.#more.#value;
  }
  later(): () => number {
    return () => this.#value++ + this.#get();
  }
}

// Initialisers that use fields above them.
class Ordered {
  #first = 2;
  #second = this.#first * 3;
  third = this.#second + this.#first;
}

// These read a private field before the instance has it, which throws.
class Early {
  first = this.read();
  #second = 1;
  read(): number {
    return this.#second;
  }
}
class EarlyOwn {
  #first: number = this.#second;
  #second = 1;
  sum(): number {
    return this.#first + this.#second;
  }
}

// Each names the other's `#value`, which is not its own.
class One {
  #value = 1;
  read(other: Two): number {
    return (other as unknown as One).#value;
  }
}
class Two {
  #value = 2;
  own(): number {
    return this.#value;
  }
}

// These need objects.
class Branded {
  #brand = true;
  static is(value: object): boolean {
    return #brand in value && value.#brand;
  }
}
class Accessor {
  #value = 1;
  get #double(): number {
    return this.#value * 2;
  }
  read(): number {
    return this.#double;
  }
}
class Taken {
  #method(): number {
    return 7;
  }
  take(): () => number {
    return this.#method;
  }
}
class Written {
  #method(): number {
    return 7;
  }
  write(): void {
    (this as any).#method = 1;
  }
}

export function main(): void {
  const account = new Account(100);
  console.log(account.deposit(60), account.deposit(50), account.deposit(1), account.bump());
  console.log(account.balance, account.last()?.total(), account.last()?.second());
  console.log(account.last()!.is(account.last()), account.last()!.is(null));
  attempt(() => account.of(undefined));

  const box = new Box();
  attempt(() => box.read(box));
  attempt(() => box.read(undefined));
  attempt(() => box.write(undefined));
  attempt(() => box.update(null));
  attempt(() => box.call(undefined));
  attempt(() => box.maybe(undefined));
  attempt(() => box.maybe(box));
  console.log(box.fill(), box.fill());
  const later = box.later();
  console.log(later(), later(), box.read(box));

  const boxes: Box[] = [];
  for (let i = 0; i < 3; i++) boxes.push(new Box());
  let sum = 0;
  for (const each of boxes) sum += each.fill();
  console.log(sum);

  console.log(new Ordered().third);
  attempt(() => new Early().first);
  attempt(() => new EarlyOwn().sum());
  attempt(() => new One().read(new Two()));
  console.log(new Two().own(), Branded.is(new Branded()), Branded.is({}));
  console.log(new Accessor().read(), new Taken().take()());
  attempt(() => new Written().write());
}
