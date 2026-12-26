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
}
