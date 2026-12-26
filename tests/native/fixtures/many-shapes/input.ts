// One read that sees more kinds of objects than it can remember, while prototypes change.

const read = (value: any): any => value.wanted;
const has = (value: any): boolean => "wanted" in value;

export function main(): void {
  const parent: any = { wanted: "inherited" };
  const objects: any[] = [];
  for (let i = 0; i < 20; i++) {
    objects.push({ [`own${i}`]: i, wanted: i });
    objects.push(Object.assign(Object.create(parent), { [`child${i}`]: i }));
    objects.push({ [`none${i}`]: i });
  }
  objects.push(Object.assign(Object.create({ get wanted() { return (this as any).other; } }), { other: "getter" }));
  objects.push(Object.freeze({ wanted: "frozen" }), new Proxy({}, { get: (_, key) => `proxy ${String(key)}` }), [1], "text", 5);
  const show = (): void => console.log(objects.map((it) => String(read(it))).join(" "));
  const count = (): void => console.log(objects.filter((it) => typeof it === "object" && has(it)).length);
  for (let i = 0; i < 3; i++) show();
  count();
  parent.wanted = "changed";
  show();
  delete parent.wanted;
  show();
  count();
  Object.defineProperty(parent, "wanted", { configurable: true, get: () => "from a getter" });
  show();
  (Object.prototype as any).wanted = "everywhere";
  show();
  delete (Object.prototype as any).wanted;
  for (const object of objects.slice(0, 60)) delete object.wanted;
  show();
  for (const object of objects.slice(0, 60)) Object.setPrototypeOf(object, null);
  show();
  count();
}
