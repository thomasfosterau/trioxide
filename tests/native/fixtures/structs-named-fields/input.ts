// Fields of instances and objects that a program reads by names it calculates.
class Named {
  constructor(readonly name: string, protected size: number, readonly tags?: string[]) {}
  get label(): string { return `<${this.name}>`; }
  grow(by: number) { this.size += by; return this; }
}
class Priced extends Named {
  price = 0; "with space" = true; later?: number;
  static made = 3;
}
type Key = "name" | "size" | "label" | "price" | "tags" | "größer" | "with space" | "later" | "missing" | "toString" | "grow";
// Objects that literals make.
interface Point { x: number; y: number; name?: string }
function pick<K extends keyof Point>(point: Point, key: K): Point[K] { return point[key]; }
function max<T>(items: T[], key: keyof T): T { return items.reduce((a, b) => (a[key] >= b[key] ? a : b)); }

export function main(): void {
  const keys: Key[] = ["name", "size", "label", "price", "tags", "größer", "with space", "later", "missing", "toString", "grow"];
  const read = (it: Named, key: string) => (it as unknown as Record<string, unknown>)[key];
  const show = (value: unknown) => (typeof value === "function" ? `function ${value.name}` : JSON.stringify(value) ?? "undefined");
  const plain = new Named("a", 1, ["x"]);
  const priced = new Priced("b", 2);
  priced.price = 9; plain.grow(4);
  for (const it of [plain, priced]) console.log(keys.map((key) => `${key}=${show(read(it, key))}`).join(" "));
  const points: Point[] = []; for (let i = 0; i < 5; i++) points.push(i % 2 ? { x: i, y: -i } : { x: -i, y: i * 2, name: `p${i}` });
  console.log(points.map((it) => pick(it, "x")).join(), points.map((it) => pick(it, "name")).join(), max(points, "x").y, max(points, "y").x);
  let evaluated = ""; const note = <T,>(text: string, value: T): T => { evaluated += text; return value; };
  console.log(note("o", points[1]!)[note("k", "y" as const)], evaluated);
  const none = points.find((it) => it.x > 99);
  try { console.log(pick(none!, "x")); } catch (error) { console.log(String(error)); }
  console.log(none?.["x"], pick(points[0]!, Object.keys(points[0]!)[1] as "y"));
  const extra = priced as unknown as Record<string, unknown>; extra["added"] = "new"; extra["price"] = 11;
  console.log(read(priced, "added"), read(priced, "price"), priced.price, Object.keys(priced).join());
}
