// Functions that a parameter holds, given to the methods of lists.

interface Entity {
  id: string;
}

class User implements Entity {
  constructor(
    public id: string,
    public name: string,
  ) {}
}

class Order implements Entity {
  constructor(
    public id: string,
    public total: number,
    public user: User,
  ) {}
}

class Repository<T extends Entity> {
  protected items = new Map<string, T>();

  save(it: T): T {
    this.items.set(it.id, it);
    return it;
  }

  all(): T[] {
    return Array.from(this.items.values());
  }

  where(test: (it: T, index: number) => boolean): T[] {
    return this.all().filter(test);
  }

  first(test: (it: T) => boolean): T | undefined {
    return this.all().find(test);
  }

  position(test: (it: T) => boolean): number {
    return this.all().findIndex(test);
  }

  each(visit: (it: T, index: number) => void): void {
    this.all().forEach(visit);
  }

  total(start: number, add: (sum: number, it: T) => number): number {
    return this.all().reduce(add, start);
  }

  texts(show: (it: T, index?: number) => string): string[] {
    return this.all().map(show);
  }
}

class Orders extends Repository<Order> {
  byUser(user: User): Order[] {
    return this.where((it) => it.user === user);
  }
}

/** Not only a `return`, so that it stays a function. */
function count(numbers: number[], test: (it: number) => boolean, label: string): string {
  const found = numbers.filter(test);
  const all = numbers.every(test);
  const any = numbers.some(test);
  return `${label} ${found.length} ${all} ${any}`;
}

function twice(texts: string[], change: (text: string, index: number) => string): string[] {
  let result = texts;
  for (let round = 0; round < 2; round++) result = result.map(change);
  return result;
}

/** What it is given takes the array too. */
function described(numbers: number[], show: (it: number, at: number, all: number[]) => string) {
  const shown = numbers.map(show);
  return shown.join();
}

/** What it is given sees how many arguments there are. */
function counted(numbers: number[], show: (...all: unknown[]) => number) {
  const shown = numbers.map(show);
  return shown.join();
}

function limited(numbers: number[], test: (it: number) => boolean) {
  try {
    return numbers.filter(test).length;
  } catch (error) {
    return (error as Error).message;
  }
}

export function main(): string[] {
  const out: string[] = [];
  const users = [new User("1", "Ada"), new User("2", "Bo")];
  const orders = new Orders();
  for (let i = 0; i < 9; i++) orders.save(new Order(`o${i}`, i * 5, users[i % 2]!));
  out.push(orders.byUser(users[1]!).map((it) => it.id).join());
  out.push(orders.where((it, index) => index % 3 === 0 && it.total > 0).length.toString());
  out.push(orders.first((it) => it.total > 12)?.id ?? "none");
  out.push(orders.first((it) => it.total > 100)?.id ?? "none");
  out.push(String(orders.position((it) => it.user.name === "Bo")));
  let seen = "";
  orders.each((it, index) => {
    seen += `${it.id}:${index} `;
  });
  out.push(seen);
  out.push(String(orders.total(1, (sum, it) => sum + it.total)));
  out.push(orders.texts((it) => it.user.name).join());
  out.push(orders.texts((it, index) => `${it.id}${index}`).join());

  const numbers = [3, 1, 4, 1, 5, 9, 2, 6];
  const least = numbers.length / 2;
  out.push(count(numbers, (it) => it > least, "large"));
  out.push(count(numbers, (it) => it > 0, "positive"));
  out.push(count([], () => false, "empty"));
  out.push(twice(["a", "b"], (text, index) => text + index).join());
  out.push(twice(["a", "b"], (text) => text.toUpperCase()).join());
  out.push(described([1, 2, 3], (it, at, all) => `${it}@${at}/${all.length}`));
  out.push(described([1, 2, 3], (it) => String(it * 2)));
  out.push(counted([1, 2], (...all) => all.length));
  out.push(counted([1, 2], (it) => Number(it) + 1));
  out.push(
    String(
      limited(numbers, (it) => {
        if (it === 9) throw new Error("too large");
        return true;
      }),
    ),
  );
  return out;
}
