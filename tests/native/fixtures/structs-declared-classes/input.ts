// Instances that come back from code without types are what their variables and private fields are
// declared to hold.
import { Left } from "./left.js";
import { Right } from "./right.js";

class Account {
  #balance = 0;
  constructor(readonly id: string) {}
  deposit(amount: number): number {
    this.#balance += amount;
    return this.#balance;
  }
  get balance(): number {
    return this.#balance;
  }
}

class Savings extends Account {
  override deposit(amount: number): number {
    return super.deposit(amount * 2);
  }
}

class Bank {
  #accounts = new Map<string, Account>();
  add(it: Account): Account {
    this.#accounts.set(it.id, it);
    return it;
  }
  find(id: string): Account | undefined {
    return this.#accounts.get(id);
  }
  static isBank(it: object): boolean {
    return #accounts in it;
  }
}

interface Options {
  bank?: Bank;
  owner?: Account | null;
}

class Service {
  #bank: Bank;
  #owner: Account | null | undefined;
  constructor(options: Options = {}) {
    this.#bank = options.bank || new Bank();
    this.#owner = options.owner;
  }
  get bank(): Bank {
    return this.#bank;
  }
  pay(id: string, amount: number): number {
    const account = this.#bank.find(id) ?? this.#bank.add(new Savings(id));
    return account.deposit(amount);
  }
  owner(): string {
    if (this.#owner === null) return "nobody";
    return this.#owner === undefined ? "unknown" : `${this.#owner.id} ${this.#owner.balance}`;
  }
  broken(): string {
    try {
      return (this.#bank as any).missing();
    } catch (error) {
      return (error as Error).message;
    }
  }
}

interface Store {
  get(id: string): Account | undefined;
  set(id: string, it: Account): void;
}

// What these functions return comes from code without types too.
class Registry {
  #store: Store;
  constructor(store?: Store) {
    this.#store = store ?? new Map<string, Account>();
  }
  get(id: string): Account | undefined {
    return this.#store.get(id);
  }
  // This cast is no guess, but `asserted` makes one.
  same(id: string): Account | null {
    return (this.#store.get(id) as Account | undefined) ?? null;
  }
  make(id: string): Account {
    const old = this.get(id);
    if (old) return old;
    const made = new Account(id);
    this.#store.set(id, made);
    return made;
  }
  get first(): Account | undefined {
    return this.#store.get("first")!;
  }
}

const load = (from: any): Account => {
  return from.account;
};

function asserted(from: any): Account {
  return from.missing as Account;
}

async function later(from: any): Promise<Account> {
  return from.account;
}

function* each(from: any): Generator<Account, Account> {
  yield from.account;
  return from.account;
}

function pick(from: any, key: string): any {
  return from[key];
}

export function main() {
  const options: Options = JSON.parse("{}");
  const empty = new Service(options);
  console.log(empty.pay("a", 1), empty.pay("a", 2), empty.owner(), empty.broken());

  const bank = new Bank();
  const owner = bank.add(new Account("o"));
  const given: any = { bank, owner };
  const service = new Service(given);
  console.log(service.pay("o", 5), service.owner(), service.bank === bank, owner.balance);
  console.log(new Service({ owner: null }).owner(), Bank.isBank(service.bank), Bank.isBank({}));

  const back: Account = pick(given, "owner");
  const none: Account | undefined = pick(given, "nothing");
  console.log(back === owner, back.deposit(1), none === undefined, none?.balance);
  let account: Account | null = pick(JSON.parse('{"it":null}'), "it");
  console.log(account === null);
  account = pick({ it: new Savings("s") }, "it");
  console.log(account!.deposit(4), account instanceof Savings, Object.keys(account!).join());

  // These two are at the same place in their modules, and only one has fields of its own.
  const sides = [new Left("l"), new Right("r")];
  for (const side of sides) {
    side.start(3);
    console.log(Object.keys(side).join(), JSON.stringify(side), side.show());
  }

  for (const registry of [new Registry(), new Registry(new Map())]) {
    const first = registry.make("first");
    first.deposit(2);
    console.log(registry.get("first") === first, registry.get("no") === undefined);
    console.log(registry.first!.deposit(3), registry.same("first")?.balance, registry.same("no"));
    const holder = { account: registry.first };
    console.log(load(holder).deposit(1), asserted(holder) === undefined);
    for (const it of each(holder)) console.log(it.deposit(1));
    later(holder).then((it) => console.log(it.deposit(1), it === first));
  }
}
