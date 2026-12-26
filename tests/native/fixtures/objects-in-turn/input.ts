// Accesses that see many kinds of objects, but one of them for a while before the next.

const out: string[] = [];

function read(it: any): any {
  return it.value;
}

function write(it: any, value: any): void {
  it.value = value;
}

/** An object with a layout of its own, whose `value` is its own, inherited or missing. */
function make(index: number): any {
  const prototype: any = index % 3 === 1 ? { value: `inherited ${index}` } : {};
  const it = Object.create(prototype);
  for (let i = 0; i < index; i++) it[`before${i}`] = i;
  if (index % 3 === 0) it.value = `own ${index}`;
  it[`after${index}`] = index;
  return it;
}

function inTurn(): void {
  for (let index = 0; index < 40; index++) {
    const it = make(index);
    const seen = new Set<any>();
    for (let i = 0; i < 5; i++) seen.add(read(it));
    out.push([...seen].join());
  }
}

/** What an access found changes after it has remembered that. */
function changed(): void {
  for (let index = 40; index < 52; index++) {
    const it = make(index);
    for (let i = 0; i < 4; i++) read(it);
    const prototype = Object.getPrototypeOf(it);
    prototype.value = "changed";
    const first = read(it);
    delete prototype.value;
    const second = read(it);
    Object.setPrototypeOf(it, { value: "another" });
    const third = read(it);
    delete it.value;
    const fourth = read(it);
    Object.defineProperty(it, "value", { get: () => "got", configurable: true });
    out.push([first, second, third, fourth, read(it), read(it)].join());
  }
}

function written(): void {
  for (let index = 60; index < 80; index++) {
    const it = make(index);
    for (let i = 0; i < 4; i++) write(it, i);
    const before = it.value;
    Object.defineProperty(it, "value", { value: "fixed", writable: false });
    let error = "";
    for (let i = 0; i < 3; i++) {
      try {
        write(it, i);
      } catch (thrown) {
        error = (thrown as Error).name;
      }
    }
    out.push([before, it.value, error, Object.keys(it).length].join());
  }
}

/** Two kinds that alternate, and pairs of many. */
function mixed(): void {
  const all = Array.from({ length: 12 }, (_, index) => make(index));
  let text = "";
  for (let i = 0; i < 60; i++) text += `${read(all[i % 2])};`;
  for (let i = 0; i < 60; i++) text += `${read(all[(i >> 1) % 12])};`;
  for (let i = 0; i < 60; i++) text += `${read(all[(i * 7) % 12])};`;
  out.push(text);
}

export function main() {
  inTurn();
  changed();
  written();
  mixed();
  return out;
}
