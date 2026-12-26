// Helpers that change the prototypes they are given.

function extend(target: any, name: string, value: unknown): void {
  target[name] = value;
}

function first(target: any): void {
  const { constructor } = target;
  const prototype = constructor.prototype;
  prototype.first = function (this: unknown[]) {
    return this[0];
  };
}

function wrapped(list: unknown): void {
  const proto = Object.getPrototypeOf(list);
  const push = proto.push;
  proto.push = function (this: unknown[], ...items: unknown[]) {
    return push.apply(this, items.map((item) => `pushed ${item}`));
  };
}

const { getPrototypeOf } = Object;
const world = globalThis as any;

function more(): void {
  const proto = getPrototypeOf([]);
  proto.second = function (this: unknown[]) {
    return this[1];
  };
  world.Map.prototype.size2 = function (this: Map<unknown, unknown>) {
    return this.size * 2;
  };
}

export function main(): void {
  const list: any = ["a", "b"];
  extend(Array.prototype, "last", function (this: unknown[]) {
    return this[this.length - 1];
  });
  first(list);
  console.log(list.last(), list.first());
  more();
  console.log(list.second(), (new Map([[1, 2]]) as any).size2());
  wrapped(list);
  const names: string[] = [];
  names.push("c");
  names.push("d");
  console.log(names.join(), names.length);
  // Other programs in this process have their own arrays, but this one's stay changed.
}
