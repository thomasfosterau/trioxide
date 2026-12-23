// Explicit resource management, which Node 22 can't run: expected.txt has the right output.

class Resource {
  constructor(readonly name: string, private fails = false) { console.log("open", name); }
  [Symbol.dispose]() { console.log("close", this.name); if (this.fails) throw new Error(`closing ${this.name}`); }
}
class AsyncResource {
  constructor(readonly name: string) {}
  async [Symbol.asyncDispose]() { await null; console.log("async closed", this.name); }
}
function early() {
  using r = new Resource("early");
  return `returned with ${r.name}`;
}
function* generator() {
  using r = new Resource("in generator");
  yield r.name;
  yield "never";
}

// Called directly, returning a number from inside the block that disposes.
function returnsNumber(n: number): number {
  using resource = { [Symbol.dispose]: () => console.log(`disposed ${n}`) };
  return n + (resource ? 1 : 0);
}

export async function main() {
  {
    using first = new Resource("first");
    using second = new Resource("second"), nothing = null, missing = undefined;
    console.log("body", first.name, second.name, nothing, missing);
  }
  console.log(early());
  for (using r of [new Resource("a"), new Resource("b")]) { if (r.name === "b") break; console.log("loop", r.name); }
  for (const name of generator()) { console.log(name); break; }
  try {
    using bad = new Resource("bad", true), worse = new Resource("worse", true);
    throw new Error("body");
  } catch (e: any) {
    console.log(e.name, e.message, e.error.message, e.suppressed.name, e.suppressed.error.message, e.suppressed.suppressed.message);
  }
  try { using wrong = {} as any; } catch (e) { console.log((e as Error).name); }
  {
    await using a = new AsyncResource("a");
    await using b = new AsyncResource("b");
    using c = new Resource("c");
    console.log("async body", a.name, b.name, c.name);
  }
  for (await using r of [new AsyncResource("x"), new AsyncResource("y")]) console.log(r.name);
  for await (using r of [Promise.resolve(new Resource("awaited"))]) console.log(r.name);
  using stack = new DisposableStack();
  stack.defer(() => console.log("deferred"));
  const used = stack.use(new Resource("stacked"));
  stack.adopt(used.name, (name) => console.log("adopted", name));
  const moved = stack.move();
  console.log(stack.disposed, moved.disposed);
  moved.dispose();
  const asyncStack = new AsyncDisposableStack();
  asyncStack.use(new AsyncResource("in stack"));
  asyncStack.defer(async () => console.log("async deferred"));
  await asyncStack.disposeAsync();
  console.log("end");
  console.log('number', returnsNumber(1) + 1);
}
