// Properties that are removed: the last one of an object, which then is as before, and others.
function shown(object: object) {
  return `${Reflect.ownKeys(object).map(String).join()} ${JSON.stringify(object)}`;
}

function read(object: any) {
  return [object.a, object.b, object.c, object.d, "c" in object];
}

export function main() {
  const symbol = Symbol("s");
  for (let round = 0; round < 4; round++) {
    const all: any[] = [];
    for (let i = 0; i < 4; i++) {
      const object: any = { a: i, b: "b" };
      object.c = [i];
      all.push(object);
    }
    const [first, second, third, fourth] = all;
    delete first.c;
    delete second.c;
    second.c = "again";
    delete third.c;
    third.d = "d";
    third.c = "after";
    delete fourth.a;
    fourth.a = "last";
    for (const object of all) console.log(shown(object), read(object));
    for (const name of ["c", "b", "a", "a"]) {
      console.log(delete first[name], shown(first), read(first));
    }
    first.b = 1;
    first.a = 2;
    console.log(shown(first), shown({ b: 1, a: 2 }));

    const special: any = { a: 1 };
    Object.defineProperty(special, "b", { get: () => "got", enumerable: true, configurable: true });
    special[symbol] = 3;
    console.log(delete special[symbol], shown(special), special.b, special[symbol]);
    console.log(delete special.b, shown(special), special.b);
    special.b = "plain";
    console.log(shown(special), Object.getOwnPropertyDescriptor(special, "b"));
    Object.defineProperty(special, "c", { value: 1 });
    console.log(Reflect.deleteProperty(special, "c"), shown(special));
  }

  // What was found through a prototype is found again after it changes.
  const parent: any = { a: "parent's a" };
  const child: any = Object.create(parent);
  const found: unknown[] = [];
  for (let i = 0; i < 8; i++) {
    if (i % 4 === 1) parent.b = i;
    if (i % 4 === 3) delete parent.b;
    if (i % 2 === 0) child.b = "own";
    found.push(child.b, child.a);
    delete child.b;
    found.push(child.b);
  }
  console.log(found);

  // An object used as a table, with one entry at a time and then many.
  const table: Record<string, number> = {};
  let sum = 0;
  for (let i = 0; i < 1000; i++) {
    table[`key${i}`] = i;
    sum += table[`key${i}`];
    delete table[`key${i}`];
  }
  console.log(sum, shown(table));
  for (let i = 0; i < 30; i++) table[`key${i}`] = i;
  for (let i = 29; i > 3; i--) delete table[`key${i}`];
  console.log(shown(table));
  const frozen: any = Object.freeze({ a: 1, b: 2 });
  console.log(Reflect.deleteProperty(frozen, "b"), shown(frozen));

  const named: any = function original() {};
  named.extra = 1;
  delete named.extra;
  delete named.name;
  console.log(shown(named), named.name, named.length, named.extra);
}
