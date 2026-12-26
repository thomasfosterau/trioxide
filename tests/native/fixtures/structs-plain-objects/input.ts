// Helpers that ask what an object is get hold of prototypes, but only read them.

function hasObjectPrototype(value: any): boolean {
  return Object.prototype.toString.call(value) === "[object Object]";
}

function isPlainObject(value: any): value is Record<string, unknown> {
  if (!hasObjectPrototype(value)) return false;
  const objectPrototype = Object.getPrototypeOf(value);
  const ctor = objectPrototype?.constructor;
  if (ctor === undefined) return true;
  if (typeof ctor !== "function") return false;
  const prot = ctor.prototype;
  if (!hasObjectPrototype(prot)) return false;
  if (!prot.hasOwnProperty("isPrototypeOf")) return false;
  return objectPrototype === Object.prototype;
}

const { getPrototypeOf, prototype: objectProto, keys: getKeys } = Object;
const hasDeno = "Deno" in globalThis;

function keysOf(value: any): string[] | undefined {
  return value && typeof value === "object" && getPrototypeOf(value) === objectProto ? getKeys(value) : undefined;
}

function nameOf(value: object): string {
  const maker = value.constructor;
  return maker ? maker.name : "none";
}

class Point {
  static made = 0;
  constructor(readonly x: number, readonly y: number) {
    Point.made++;
  }
  plus(other: Point): Point {
    return new Point(this.x + other.x, this.y + other.y);
  }
}

class Other {
  value = 1;
}

interface Order {
  id: number;
  total?: number;
}

export function main(): void {
  const values: unknown[] = [{}, { a: 1 }, [], new Other(), Object.create(null), null, 1, new Map()];
  console.log(values.map(isPlainObject).join());
  console.log(keysOf({ a: 1, b: 2 }), keysOf([1]), keysOf(null), hasDeno);
  console.log(nameOf({}), nameOf([]), nameOf(new Other()), nameOf(new Map()));

  let point = new Point(0, 0);
  for (let index = 0; index < 5; index++) point = point.plus(new Point(index, 1));
  console.log(point.x, point.y, Point.made);
  const orders: Order[] = [{ id: 1 }, { id: 2, total: 5 }];
  orders.push({ id: 3, total: 7 });
  let sum = 0;
  for (const order of orders) sum += order.total ?? 0;
  console.log(sum, orders.length);
}
