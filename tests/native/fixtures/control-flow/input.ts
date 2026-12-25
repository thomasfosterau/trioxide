// Statements: labels, `switch`, `try`/`finally` with every completion, loops, comma, `do`.

function finallyWins(kind: string) {
  try {
    if (kind === "throw") throw new Error("inner");
    if (kind === "return") return "try";
    return "end";
  } catch (error) {
    return "caught " + (error as Error).message;
  } finally {
    if (kind === "override") return "finally";
    console.log("cleanup", kind);
  }
}
function finallyBreaks() {
  const seen: string[] = [];
  outer: for (let i = 0; i < 4; i++) {
    for (let j = 0; ; j++) {
      try {
        if (j === 1 && i === 1) continue outer;
        if (i === 3) break outer;
        if (j === 2) break;
        seen.push(`${i}${j}`);
      } finally {
        seen.push("f");
      }
    }
    seen.push("e" + i);
  }
  return seen.join(" ");
}
function swallow() {
  for (;;) {
    try {
      throw 1;
    } finally {
      break;
    }
  }
  return "swallowed";
}
function pick(value: unknown) {
  switch (value) {
    case 1:
      return "one";
    case "1":
      return "string one";
    case NaN:
      return "never";
    case null:
    case undefined:
      return "nullish";
    default:
      return "other";
  }
}
function fall(n: number) {
  const out: string[] = [];
  switch (n) {
    default:
      out.push("default");
    case 1:
      out.push("one");
    case 2: {
      let scoped = "two";
      out.push(scoped);
      break;
    }
    case 3:
      const late = 3;
      out.push("three" + late);
  }
  return out;
}
function nested() {
  try {
    try {
      throw new TypeError("a");
    } finally {
      console.log("inner finally");
    }
  } catch ({ name, message }: any) {
    try {
      throw new RangeError(`${name}/${message}`);
    } catch (e) {
      return String(e);
    }
  }
}
export function main() {
  for (const kind of ["throw", "return", "override", "none"]) console.log(finallyWins(kind));
  console.log(finallyBreaks());
  console.log(swallow());
  console.log([1, "1", NaN, null, undefined, 2].map(pick));
  console.log([0, 1, 2, 3].map(fall));
  console.log(nested());
  let i = 0;
  do { i++; if (i === 2) continue; } while (i < 5);
  console.log(i);
  block: { if (i) break block; console.log("unreachable"); }
  const keys: string[] = [];
  for (const key in { b: 1, a: 2, 3: 1, 1: 1, __proto__: { inherited: 1, a: 3 } }) keys.push(key);
  // What it inherits is looked at when its own keys are done.
  class Base { own = 1; method() {} }
  class Derived extends Base { more = 2; }
  for (const key in new Derived()) keys.push(key);
  const root: Record<string, unknown> = { __proto__: null, [Symbol("s")]: 1 };
  const middle = Object.defineProperty(Object.create(root), "hidden", { value: 1 });
  const leaf = Object.assign(Object.create(middle), { own: 1 });
  for (const key in leaf) {
    keys.push(key);
    root.late = root.hidden = 1;
  }
  const traps = { ownKeys: () => ["trapped"], getOwnPropertyDescriptor: () => ({ value: 1, enumerable: true, configurable: true }) };
  for (const key in Object.create(new Proxy({}, traps))) keys.push(key);
  for (const key in new Proxy({}, { ...traps, getPrototypeOf: () => ({ after: 1 }) })) keys.push(key);
  (Object.prototype as any).patched = 1;
  for (const key in { first: 1 }) keys.push(key);
  delete (Object.prototype as any).patched;
  for (const index in ["x", "y"]) keys.push(index + typeof index);
  for (const nothing in null as any) keys.push(nothing);
  console.log(keys);
  let a, b;
  for (a = 0, b = 10; a < b; a++, b--);
  console.log(a, b, (1, 2, 3));
  const target: { p?: number; q?: number[] } = { q: [] };
  for (target.p of [1, 2]) target.q!.push(target.p!);
  for ([target.p] of [[7], [8]]) target.q!.push(target.p!);
  console.log(target);
  if (i > 100) console.log("no"); else if (i > 4) console.log("yes"); else console.log("no");
  try { throw undefined; } catch { console.log("no binding"); }
  while (true) { if (i-- < 0) break; }
  console.log(i);
  l1: l2: for (const x of [1, 2, 3]) { if (x === 2) continue l1; if (x === 3) break l2; console.log("x", x); }
  let text = "";
  for (let i = 0; i < 3; i++) switch (i) { case 1: continue; default: text += i; }
  console.log(text);
  var hoisted = 1; { var hoisted = 2; }
  console.log(hoisted);
}
