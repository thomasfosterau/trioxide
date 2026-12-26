// Fields that TypeScript leaves out for targets before ES2022, as nothing in their class assigns
// them. Code outside of it does.
class Source {
  declare source: Source | undefined;
  declare operator: Operator | undefined;
  constructor(readonly start: number) {}
  lift(operator: Operator): Source {
    const lifted = new Source(this.start);
    lifted.source = this;
    lifted.operator = operator;
    return lifted;
  }
  run(): number {
    const { operator, source } = this;
    return operator && source ? operator.apply(source.run()) : this.start;
  }
}
class Operator {
  constructor(readonly by: number) {}
  apply(value: number): number {
    return value * this.by + 1;
  }
}

class Base {
  a = 1;
  sum(): number {
    return this.a;
  }
}
class Left extends Base {
  declare extra: number | undefined;
  override sum(): number {
    return this.a + (this.extra ?? 100);
  }
}
class Right extends Base {
  declare extra: string | undefined;
  override sum(): number {
    return this.a + (this.extra?.length ?? 200);
  }
}

// Code gives instances of a class and of its parent the same field.
class Parent {
  declare tag: string | undefined;
  p = 1;
}
class Child extends Parent {
  c = 2;
  declare note: string | undefined;
}

class Seen {
  first = 1;
  declare late: number | undefined;
}

// `toString` is inherited, and `twice` has a setter.
class Named {
  declare toString: () => string;
  value = 3;
  get twice(): number {
    return this.value * 2;
  }
  set twice(it: number) {
    this.value = it / 2;
  }
}

// One that extends it assigns it itself.
class Plain {
  declare tag: string | undefined;
  p = 1;
  get(): number {
    return this.p;
  }
}
class Tagged extends Plain {
  override tag: string | undefined = "c";
}

// Only one of these has a tag, and that is what the test finds out.
class Item {
  size = 1;
  get(): number {
    return this.size;
  }
}
class Marked extends Item {
  mark: string | undefined = "m";
}
class Counted extends Item {
  count = 3;
}
class Counter {
  declare count: number | undefined;
  declare last: Counter | null;
  sum(): number {
    return (this.count ?? 0) + (this.last?.count ?? 0);
  }
}
function count(it: Counter | null): void {
  it!.count = (it!.count ?? 0) + 1;
  it!.count++;
  it!.last = it;
}

function touch(it: Item): void {
  if (it instanceof Marked) it.mark = "long";
  else if (it instanceof Counted) it.count += 4;
}

export function main(): void {
  let source = new Source(3);
  for (let i = 0; i < 5; i++) source = source.lift(new Operator(i + 1));
  console.log(source.run(), new Source(1).source === undefined, source.source?.source?.start);

  const left = new Left();
  const right = new Right();
  const all: Base[] = [left, right, new Left()];
  console.log(all.map((it) => it.sum()).join());
  left.extra = 5;
  right.extra = "four";
  console.log(all.map((it) => it.sum()).join());

  const child = new Child();
  child.note = "n";
  child.tag = "t";
  const parent = new Parent();
  parent.tag = "u";
  console.log(child.note + child.tag + parent.tag + child.p + child.c);
  console.log(JSON.stringify(child), JSON.stringify(parent), JSON.stringify(new Child()));

  const seen = new Seen();
  console.log("late" in seen, seen.late, Object.keys(seen).join());
  seen.late = 7;
  console.log("late" in seen, seen.late, Object.keys(seen).join());
  seen.late += 2;
  seen.late++;
  console.log(seen.late, JSON.stringify({ ...seen }));

  const named = new Named();
  console.log(typeof named.toString);
  named.toString = () => "named " + named.value;
  named.twice = 20;
  console.log(`${named}`, named.twice);

  const plain = new Plain();
  plain.tag = "u";
  console.log(plain.tag, JSON.stringify(plain), Object.keys(plain).join(), plain.get());
  console.log(JSON.stringify(new Tagged()), JSON.stringify(new Plain()));

  const items = [new Item(), new Marked(), new Counted()];
  let total = 0;
  for (const it of items) {
    touch(it);
    total += it.get() + (it instanceof Counted ? it.count : 0);
    if (it instanceof Marked) total += it.mark!.length;
  }
  console.log(total);

  const counter = new Counter();
  count(counter);
  count(counter);
  console.log(counter.sum(), Object.keys(counter).join());
  try {
    count(null);
  } catch (error) {
    console.log((error as Error).message);
  }
}
