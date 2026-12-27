// Objects from literals whose prototype or `lastIndex` built-in functions change.

const parent = { greet: () => "hi" };
const child: { own: number; greet?: () => string } = { own: 1 };
Object.setPrototypeOf(child, parent);

function search(result: unknown): unknown {
  const pattern = { flags: "", lastIndex: 7 as unknown, exec: () => result };
  const found = RegExp.prototype[Symbol.search].call(pattern as unknown as RegExp, "text");
  return [found, pattern.lastIndex];
}

export function main(): void {
  console.log(child.greet?.(), child.own, Object.getPrototypeOf(child) === parent);
  console.log(search(null), search({ index: 3 }));
}
