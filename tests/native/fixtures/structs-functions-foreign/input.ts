// Parameters that code only calls, which get both functions that the compiler knows and values of
// any type. The latter become functions of the same kind. What they are called with, what they
// return and the error for what isn't callable have to stay the same.

class Writer {
  parts: string[] = [];
  depth = 0;

  constructor(depth: number) {
    this.depth = depth;
  }

  push(text: string): void {
    this.parts.push(`${this.depth}:${text}`);
  }

  child(render: (writer: Writer) => unknown): unknown {
    const writer = new Writer(this.depth + 1);
    const result = within(() => render(writer));
    this.parts.push(...writer.parts);
    return result;
  }

  // Keeps the function longer than the call.
  later(render: (writer: Writer) => unknown): () => unknown {
    return () => render(this);
  }

  named(name: string, render: (writer: Writer, name: string) => unknown = fallback): unknown {
    return render(this, name);
  }

  async wait(render: (writer: Writer) => unknown): Promise<string> {
    const result = await render(this);
    return `waited for ${String(result)}`;
  }

  // Passes another number of arguments in each call.
  uneven(render: (...all: unknown[]) => unknown, isShort: boolean): unknown {
    return isShort ? render(this.depth) : render(this.depth, "second");
  }

  forward(work: (writer: Writer) => unknown): unknown {
    return apply(work, this);
  }
}

function fallback(writer: Writer, name: string): string {
  writer.push(`fallback for ${name}`);
  return "fallback";
}

let running = 0;

function within(work: () => unknown): unknown {
  running++;
  try {
    return work();
  } finally {
    running--;
  }
}

function apply(work: (writer: Writer) => unknown, writer: Writer): unknown {
  return work(writer);
}

function twice(work: (count: number) => number): unknown {
  return work(1) + work(2);
}

function once(work: () => unknown): () => unknown {
  let value: unknown = running;
  let isDone = false;
  return () => {
    if (!isDone) value = work();
    isDone = true;
    return value;
  };
}

// Either the function itself or another goes on.
function lazy(isOnce: boolean, work: () => unknown): (...all: unknown[]) => unknown {
  return counting(isOnce ? once(work) : work);
}

function counting(work: () => unknown): (...all: unknown[]) => unknown {
  return function () {
    return [arguments.length, describe(work())].join();
  };
}

function describe(value: unknown): string {
  if (value instanceof Writer) return `writer ${value.depth} ${value.parts.join("|")}`;
  return typeof value === "string" ? value : String(value);
}

// Nothing knows what is in these.
const unknown: Record<string, any> = {
  counted(this: unknown) {
    return `${arguments.length} ${this === undefined} ${describe(arguments[0])}`;
  },
  rest: (...all: unknown[]) => `${all.length} ${all.map(describe).join()}`,
  writer: (writer: any) => {
    writer.push("from outside");
    writer.depth += 10;
    return writer;
  },
  double: (count: any) => count * 2,
  text: () => "text",
  throws() {
    throw new RangeError("from outside");
  },
  async slow(writer: any) {
    await null;
    writer?.push?.("slow");
    return writer?.depth;
  },
  Class: class {},
  number: 5,
  nothing: null,
  object: {},
};

function attempt(work: () => unknown): void {
  try {
    console.log(describe(work()));
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

function typed(): void {
  const writer = new Writer(0);
  writer.child((it) => {
    it.push("a");
    it.child((inner) => inner.push(`b${it.depth}`));
    it.push(`c${running}`);
  });
  const later = writer.later((it) => {
    it.push("later");
    return it.depth;
  });
  console.log(later(), later());
  console.log(writer.named("x"), writer.named("y", (it, name) => (it.push(name), name.length)));
  console.log(writer.uneven((a) => a, true), writer.uneven((a, b) => [a, b].join(), false));
  console.log(writer.forward((it) => it.parts.length));
  console.log(twice((count) => count * 3));
  let calls = 0;
  const [own, again] = [lazy(true, () => ++calls), lazy(false, () => ++calls)];
  console.log(own(), own(1), again(), again(1, 2), calls);
  console.log(writer.parts.join());
}

function untyped(it: any): void {
  for (const name of [...Object.keys(unknown), "missing"]) {
    const value = unknown[name];
    const work = value;
    console.log(name);
    attempt(() => it.child(value));
    attempt(() => it.later(value)());
    attempt(() => it.named("name", value));
    attempt(() => it.uneven(value, true));
    attempt(() => it.uneven(value, false));
    attempt(() => it.forward(value));
    attempt(() => twice(work));
    attempt(() => lazy(true, value)(1));
    attempt(() => lazy(false, value)(1, 2));
  }
  attempt(() => it.child());
  attempt(() => it.named("only"));
  // One of ours comes back from code that knows nothing of it.
  const own = (writer: Writer) => writer.push("own");
  const kept: any = [own];
  attempt(() => it.child(kept[0]));
  attempt(() => it.child(own));
  console.log(kept[0] === own, describe(it));
}

async function waiting(it: any): Promise<void> {
  const writer = new Writer(7);
  console.log(await writer.wait(async (own) => {
    await null;
    own.push("awaited");
    return own.parts.length;
  }));
  console.log(await writer.wait((own) => own.depth));
  for (const name of ["slow", "text", "throws", "number"]) {
    try {
      console.log(await it.wait(unknown[name]), await writer.wait(unknown[name]));
    } catch (error) {
      console.log((error as Error).name, (error as Error).message);
    }
  }
  console.log(writer.parts.join());
}

export async function main(): Promise<void> {
  typed();
  const all: any[] = [new Writer(3)];
  untyped(all[0]);
  await waiting(all[0]);
}
