// What the code of functions passed to arrays' methods can use and do.
import { Item, heavy } from "./other.js";

function log(...values: unknown[]): void {
  console.log(...values);
}

function trees(): void {
  const root = new Item(1, "root");
  const child = new Item(2, "child");
  child.children.push(new Item(3, "grandchild"));
  root.children.push(child);
  root.children.push(new Item(4, "other"));
  log(root.count(), root.depth(), root.find(3)?.name, root.find(9)?.name);
  // A cycle through a list that `map` and `filter` make.
  const kept = root.children.filter((it) => it.id > 1);
  kept.forEach((it) => it.children.push(root));
  root.children = root.children.map((it) => it);
  log(kept.length, root.children[0].children.length, root.children[1].children[0].name);
}

function closures(): void {
  const made: (() => number)[] = [];
  let shared = 0;
  [1, 2, 3].forEach((value, index) => {
    const own = value * 10;
    // These keep the variables of each call.
    made.push(() => {
      shared += own;
      value++;
      return value + index + shared;
    });
  });
  log(made.map((it) => it()), made.map((it) => it()), shared);
  for (let index = 0; index < 2; index++) {
    [5].forEach((value) => {
      index += value - 5;
      made.push(() => index + value);
    });
  }
  log(made[3](), made[4]());
}

function names(value: number): void {
  const index = 7;
  const list = [value, index];
  const mapped = list.map((value, index) => {
    const list = value + index;
    {
      const value = list * 2;
      return value;
    }
  });
  log(mapped[0], mapped[1], value, index);
  const first = 1;
  const initial = 2;
  log(list.reduce((first, value) => first - value * initial, first + initial));
}

function nested(): void {
  const rows = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
  let steps = 0;
  const sums = rows.map((row, y) =>
    row.reduce((sum, value, x) => {
      steps++;
      return sum + (rows[x][y] === value ? 0 : value);
    }, 0),
  );
  log(sums[0], sums[1], sums[2], steps);
  const flipped = rows.map((row, y) => row.map((_, x) => rows[x][y]));
  log(flipped[0][2], flipped[2][0], flipped.every((row) => row.length === 3));
  outer: for (const row of rows) {
    inner: for (const value of row) {
      const has = row.some((other) => {
        for (const third of row) {
          if (third === other) continue;
          if (third + other === value) return true;
        }
        return false;
      });
      if (has) {
        log("has", value);
        continue outer;
      }
      if (value > 5) break inner;
    }
  }
}

function parameters(): void {
  const all = [3, 1, 2];
  // Assigned.
  const doubled = all.map((value) => {
    value *= 2;
    value++;
    return value;
  });
  log(doubled[0], doubled[1], doubled[2]);
  // Unused, and more than are given.
  log(all.filter((_value, _index) => true).length, all.filter(() => false).length);
  log(all.map((value, index, all) => value + index + all.length).length);
  // With patterns and default values.
  log(all.map((value = 5) => value + 1));
  const pairs = [{ left: 1, right: 2 }, { left: 3, right: 4 }];
  log(pairs.map(({ left, right }) => left * right));
  log(pairs.map((pair) => pair.left * pair.right)[1]);
  // Named, recursive, and with their own variables.
  log(all.map(function fact(value: number): number {
    return value < 2 ? 1 : value * fact(value - 1);
  }));
  log(all.map((value) => {
    var total = 0;
    for (var index = 0; index < value; index++) total += index;
    return total;
  }));
  log(all.map((value) => {
    function twice(): number {
      return value * 2;
    }
    return twice();
  })[0]);
  log(all.filter(heavy), all.some(heavy), all.map(String));
}

function results(): void {
  const all = [3, 1, 2, 10];
  // Conditions of every kind.
  log(all.filter((value) => value - 1).length, all.findIndex((value) => (value > 5 ? "yes" : "")));
  log(all.some(() => {}), all.every((value) => {
    if (value) return {};
  }));
  // Comparisons that aren't Numbers.
  const compare = all.slice().sort((a, b) => (a > b) as unknown as number);
  log(compare.join(","));
  log(all.slice().sort((a, b) => String(a - b) as unknown as number).join(","));
  log(all.slice().sort(() => undefined as unknown as number).join(","));
  log(all.slice().sort((a, b) => (a === 1 ? NaN : b - a)).join(",").length);
  const instances = all.map((value) => (value > 2 ? new Item(value, `i${value}`) : null));
  log(instances[0]?.name, instances[1], instances.length);
  log(instances.filter((it) => it !== null).length);
  log(instances.filter((it) => it).map((it) => it!.id).join("-"));
  const merged = all.reduce<Item | undefined>((last, value) => {
    if (last !== undefined && last.id > value) return last;
    return new Item(value, "best");
  }, undefined);
  log(merged?.id);
  log(all.reduce((counts, value) => counts.set(value % 2, value), new Map<number, number>()));
  const nothing = all.forEach((value) => value);
  log(nothing);
}

function guarded(): string {
  const all = [1, 2, 3];
  const found = all.find((value) => {
    try {
      if (value === 2) return true;
    } finally {
      log("checked", value);
    }
    return false;
  });
  all.sort((a, b) => {
    try {
      return b - a;
    } finally {
      all.length;
    }
  });
  try {
    all.forEach((value) => {
      if (value === 1) throw new RangeError("one");
    });
    return "no";
  } catch (error) {
    return `${(error as Error).name} ${found} ${all.join("")}`;
  }
}

function early(): void {
  try {
    [1].forEach((value) => log(value + later));
    const later = 1;
  } catch (error) {
    log((error as Error).name);
  }
  const uses = () => [1, 2].map((value) => value + after).join();
  const after = 10;
  log(uses());
  switch (after as number) {
    case 10:
      [1].forEach((value) => {
        inCase = value;
        log(inCase);
      });
      let inCase = 0;
  }
}

// The functions change what the expressions around them have read.
function assigned(input?: { items: number[] }): void {
  let text = "before";
  let item: Item | undefined = new Item(1, "one");
  const list = [1, 2];
  log(text, list.map((value) => (text = `after ${value}`)), text);
  log(text + list.reduce((sum, value) => ((text = "last"), sum + value), 0) + text);
  const pair = { item, had: list.some(() => ((item = undefined), true)), after: item };
  log(pair.item.name, pair.had, pair.after);
  log(input?.items.map((value) => input?.items.length + value)[0]);
  log(input?.items.find((value) => value > 1)?.toFixed(1));
  let rows = [[1, 2], [3]];
  rows.forEach((row) => {
    row.forEach((value) => {
      rows = [];
      row = [];
      text += value;
    });
  });
  log(text, rows.length);
  const lists = { all: [1, 2, 3] };
  lists.all.forEach((value) => {
    lists.all = [value];
  });
  log(lists.all[0], lists.all.length);
}

class Counter {
  #seen = 0;
  static all: number[] = [1, 2, 3];
  start = Counter.all.reduce((a, b) => a + b);
  limits = [1, 2].map((it) => it + this.start);

  count(values: number[]): number {
    values.forEach((value) => {
      if (value > 1) this.#seen += value;
      const later = () => this.#seen;
      if (value === 3) log(later());
    });
    return this.#seen;
  }

  passed(..._rest: number[]): number {
    return [1, 2].reduce((sum) => sum + arguments.length, 0);
  }
}

export async function main(): Promise<void> {
  trees();
  closures();
  names(3);
  nested();
  parameters();
  results();
  assigned();
  assigned({ items: [1, 2] });
  log(guarded());
  try {
    early();
  } catch (error) {
    log((error as Error).name);
  }
  const counter = new Counter();
  log(counter.start, counter.limits.length, counter.count([1, 2, 3]), counter.passed(1, 2, 3));
  const waited = await Promise.all([1, 2].map(async (value) => value * 2));
  log(waited);
}
