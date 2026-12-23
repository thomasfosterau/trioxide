// Fields whose initialisers are literals are defined without calling anything. The rest of a
// class can't tell.
class Base {
  log: string[] = [];
  set watched(value: unknown) { this.log.push(`set ${String(value)}`); }
}
class Fields extends Base {
  one = 1;
  negative = -1;
  zero = -0;
  yes = true;
  nothing = null;
  text = 'text';
  empty;
  typed = 5 as number;
  // Defines a property; doesn't call the setter.
  override watched = 'own';
  sum = this.one + this.negative;
  static shared = 7;
  static ['computed' + 1] = 'key';
  #hidden = 3;
  hidden(): number { return ++this.#hidden; }
}
class Again extends Fields {
  override one = 2;
  [Symbol.toStringTag] = 'Tagged';
}

// A base whose constructor returns something else gets the fields added to that.
class Returns { constructor(target: object) { return target; } }
class Stamp extends Returns { stamp = 1; #mark = 2; static read(it: any): number { return it.#mark; } }

export function main(): void {
  const a = new Fields(), b = new Fields();
  console.log(a, Object.is(a.zero, -0), a.sum, a.log);
  a.one = 10;
  console.log(a.one, b.one, a.hidden(), a.hidden(), b.hidden());
  console.log(Object.getOwnPropertyDescriptor(a, 'nothing'));
  console.log(Object.keys(new Again()), new Again().one, String(new Again()));
  console.log(Fields.shared, (Fields as any).computed1);

  const frozen = Object.freeze({});
  try {
    new Stamp(frozen);
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
  const target: any = { stamp: 0 };
  new Stamp(target);
  console.log(target, Stamp.read(target));
  try {
    new Stamp(target);
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
  let defined = '';
  new Stamp(new Proxy({}, { defineProperty(it, key, how) { defined += `${String(key)} ${how.value}`; return Reflect.defineProperty(it, key, how); } }));
  console.log(defined);
}
