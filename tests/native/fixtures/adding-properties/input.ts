// Assignments that add properties and elements, and what can be in their way.

const attempt = (run: () => unknown): unknown => {
  try {
    return run();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};
const names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "a"];

export function main(): void {
  const object: any = {};
  for (const [index, name] of names.entries()) object[name] = index;
  console.log(object, Object.keys(object).length);

  const fixed: any = Object.freeze({ a: 1 });
  const closed: any = Object.preventExtensions({ a: 1 });
  console.log(attempt(() => (fixed[names[0]] = 2)), attempt(() => (fixed[names[1]] = 2)));
  console.log(attempt(() => (closed[names[0]] = 2)), attempt(() => (closed[names[1]] = 2)), closed);

  const log: unknown[] = [];
  const parent: any = { set a(value: unknown) { log.push(["set", value]); }, get b() { return 1; } };
  Object.defineProperty(parent, "c", { value: 1, writable: false });
  const child: any = Object.create(parent);
  child[names[0]] = 5;
  console.log(attempt(() => (child[names[1]] = 5)), attempt(() => (child[names[2]] = 5)), log);
  child[names[3]] = 5;
  console.log(Object.keys(child), Object.hasOwn(child, "a"), child.hasOwnProperty("d"), "c" in child);

  const list: any[] = [];
  console.log(list.push(), list.push(1), list.push(2, 3, 4), list.push(...list), list);
  list[list.length] = "end";
  list[list.length + 2] = "gap";
  list[8] = "filled";
  console.log(list, list.length, Object.keys(list).length);
  const sparse: any[] = [];
  sparse[5_000_000] = 1;
  sparse[1] = 2;
  console.log(sparse.length, Object.keys(sparse), sparse.push(3, 4), Object.keys(sparse));

  const frozen: any = Object.freeze([1]);
  const short: any = Object.preventExtensions([1]);
  const still: any = Object.defineProperty([1], "length", { writable: false });
  for (const own of [frozen, short, still]) {
    console.log(attempt(() => own.push(2, 3)), attempt(() => (own[1] = 2)), attempt(() => (own[0] = 9)), own);
  }
  class Stack extends Array<number> {}
  const stack = new Stack();
  console.log(stack.push(1, 2), stack, Array.prototype.push.call({ length: 2 } as never, "x" as never, "y" as never));

  for (const own of [[1, , 3], "text", (a: number) => a, new Uint8Array(2), new Proxy({ x: 1 }, {})] as any[]) {
    console.log([0, 1, "0", "length", "name", "x", "9"].map((name) => Number(Object.prototype.hasOwnProperty.call(own, name))).join(""));
  }
  console.log(attempt(() => Object.prototype.hasOwnProperty.call(null, "x")));

  Object.defineProperty(Object.prototype, "3", { set(value) { log.push(["inherited", value]); }, configurable: true });
  const late: any[] = [0, 1, 2];
  late[3] = "caught";
  late[4] = "kept";
  const plain: any = {};
  plain[3] = "caught too";
  delete (Object.prototype as any)[3];
  console.log(late, plain, log.slice(1));
}
