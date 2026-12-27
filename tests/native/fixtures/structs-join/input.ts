// The text of a list's elements comes from their toString().
class Money {
  constructor(readonly cents: number) {}
  valueOf() {
    return this.cents;
  }
  toString() {
    return (this.cents / 100).toFixed(2);
  }
}
class Leaf {
  kids: Leaf[] = [];
  constructor(readonly name: string) {}
  toString(): string {
    return this.kids.length ? `${this.name}(${this.kids.join(",")})` : this.name;
  }
}
interface Shape {
  toString(): string;
}
class Sq implements Shape {
  constructor(readonly s: number) {}
  toString() {
    return "sq" + this.s;
  }
}
class Ci implements Shape {
  toString() {
    return "ci";
  }
}
class Bad {
  constructor(readonly n: number) {}
  toString() {
    if (this.n > 1) throw new Error("no " + this.n);
    list.push(new Bad(0));
    return "b" + this.n;
  }
}
const list: Bad[] = [new Bad(0), new Bad(1)];
class Num {
  constructor(readonly n: number) {}
  toString() {
    return this.n as unknown as string;
  }
}
export function main() {
  const all = [5, 3, 9].map((c) => new Money(c * 100));
  console.log(all.join(" "), all.join(), `${all.join("")}`);
  const root = new Leaf("a");
  root.kids.push(new Leaf("b"), new Leaf("c"));
  root.kids[1].kids.push(new Leaf("d"));
  console.log(String(root), [root, root].join("|"));
  const shapes: Shape[] = [new Sq(2), new Ci()];
  console.log(shapes.join(";"));
  const gaps: (Money | undefined | null)[] = [new Money(1), undefined, null, new Money(2)];
  console.log(gaps.join("-"), new Array<Money>(3).join("."), ([] as Money[]).join());
  console.log(list.join());
  list.push(new Bad(2));
  try {
    list.join();
  } catch (e) {
    console.log((e as Error).message, list.length);
  }
  for (const separator of ["", " → ", "::"]) {
    console.log(all.join(separator), ["x", "y"].join(separator), [1, 2, 3].join(separator + "."));
  }
  console.log([new Num(1), new Num(2)].join("+"));
}
