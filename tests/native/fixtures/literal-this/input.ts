// Methods of object literals that something else calls than `object.method()`.

interface Named {
  name: string;
  greet(this: Named | undefined, end?: string): string;
}

function named(name: string): Named {
  return {
    name,
    greet(end = "!") {
      return `${this === undefined ? "nobody" : this.name}${end}`;
    },
  };
}

function detached(): string[] {
  const one = named("one");
  const { greet } = one;
  const held = one.greet;
  const copy = { ...one, name: "copy" };
  const two = named("two");
  two.greet = one.greet;
  const list = [one.greet];
  const bound = one.greet.bind(two);
  return [
    greet(),
    held("?"),
    (0, one.greet)(),
    one.greet(),
    copy.greet(),
    two.greet("."),
    list[0]!.call(one),
    bound(),
    one.greet.apply(copy, ["..."]),
    ["?"].map((it) => greet(it)).join(),
  ];
}

function shapes(): unknown[] {
  const it = {
    value: 1,
    get() {
      return this.value;
    },
    old: function (this: { value: number }) {
      return this.value;
    },
    ["computed" + 1]() {
      return this.value;
    },
    async later() {
      return this.value;
    },
    count() {
      return [this.value, arguments.length];
    },
  };
  const make = (run: unknown) => {
    try {
      return typeof new (run as new () => object)();
    } catch (error) {
      return (error as Error).constructor.name;
    }
  };
  return [
    it.get.name,
    it.old.name,
    it.computed1!.name,
    Object.hasOwn(it.get, "prototype"),
    Object.hasOwn(it.old, "prototype"),
    make(it.get),
    make(it.later),
    it.get(),
    it.old(),
    it.computed1!(),
    it.count(),
    Object.keys(it),
  ];
}

// A prototype, whose methods see the objects that inherit them.
function inherited(): number[] {
  const base = {
    size: 1,
    grow() {
      return ++this.size;
    },
  };
  const child: typeof base = Object.create(base);
  return [child.grow(), child.grow(), base.size, base.grow(), child.size];
}

export function main(): string {
  return JSON.stringify([detached(), shapes(), inherited()]);
}
