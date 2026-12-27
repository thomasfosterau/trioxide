// Objects without some properties, where reading one can do something.

const log: string[] = [];

function without(from: Record<string, number>, name: string) {
  const { [name]: value, ...others } = from;
  return [value, others];
}

function dropped(from: Record<string, number>, name: string) {
  const { [name]: _, ...others } = from;
  return others;
}

type Kind = "a" | "b";
type Nothing = void;

function maybe(kind: Kind): number | undefined {
  switch (kind) {
    case "a":
      return 1;
  }
}

function nothing(kind: Kind): Nothing {
  switch (kind) {
    case "a":
      log.push("nothing");
  }
}

function every(kind: Kind): number {
  switch (kind) {
    case "a":
      return 1;
    case "b":
      return 2;
  }
}

export function main() {
  const object = {
    get a() {
      log.push("a");
      return log.length;
    },
    b: 2,
  };
  console.log(without(object, "a"), without(object, "b"), log.join());
  console.log(dropped(object, "a"), dropped(object, "none"), log.join());
  const seen = new Proxy({ c: 3, d: 4 } as Record<string, number>, {
    get: (target, name) => (log.push(String(name)), Reflect.get(target, name)),
  });
  console.log(without(seen, "c"), log.join());
  console.log(maybe("a"), maybe("b"), nothing("a"), nothing("b"), every("a"), every("b"));
}
