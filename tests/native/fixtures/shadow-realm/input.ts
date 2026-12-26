// ShadowRealm, which Node 22 only has behind a flag: expected.txt has the output.

interface Realm {
  evaluate(source: string): any;
  importValue(path: string, name: string): Promise<unknown>;
}
const { ShadowRealm } = globalThis as unknown as { ShadowRealm: new () => Realm };

let calls = 0;

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${error instanceof TypeError} ${error}`;
  }
}

export function main(): void {
  const realm = new ShadowRealm();
  console.log(realm.evaluate("var x = 1; x + 1"), "x" in globalThis, realm.evaluate("x"));

  // A compiled function in the other realm, and one from there here.
  const apply = realm.evaluate("(callback, value) => callback(value) + ' ' + (callback instanceof Function)");
  console.log(apply((value: number) => `${++calls} ${value} ${[] instanceof Array}`, 5));
  console.log(apply.name, apply.length, apply instanceof Function);

  // Each has its own built-ins, and patching one leaves the other.
  realm.evaluate("Array.prototype.join = () => 'patched'; 0");
  console.log([1, 2].join(), realm.evaluate("[1, 2].join()"));

  console.log(attempt(() => realm.evaluate("({})")));
  console.log(attempt(() => realm.evaluate("throw new RangeError('no')")));
  console.log(attempt(() => realm.evaluate("(")));
  console.log(attempt(() => apply({}, 1)));

  // Deep recursion across the boundary ends with an error, not a crash.
  const again = realm.evaluate("(callback) => callback(callback)");
  console.log(attempt(() => again(function callback(own: unknown): unknown { return again(own); })).startsWith("true TypeError"));

  // Generators and async functions of the other realm.
  const next = realm.evaluate("(() => { const it = (function* () { yield 1; yield 2 })(); return () => it.next().value })()");
  console.log(next(), next(), next());

  void modules(realm);
}

async function modules(realm: Realm): Promise<void> {
  const load = async (path: string, name: string): Promise<unknown> => {
    try {
      return await realm.importValue(path, name);
    } catch (error) {
      return `${error instanceof TypeError} ${error}`;
    }
  };
  console.log(await load("./loaded.js", "answer"));
  const double = await load("./loaded.js", "double");
  console.log(typeof double === "function" && double(4));
  console.log(await load("./loaded.js", "list"));
  console.log(await load("./loaded.js", "missing"));
  console.log(await load("./throws.js", "answer"));
}
