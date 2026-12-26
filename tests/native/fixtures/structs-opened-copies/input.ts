// Copies of objects have the properties that code added which doesn't know what they are.
// `Object(value)` is the same object, but the compiler loses track of what it is.

class Counted {
  count = 1;
  up(): void {
    this.count++;
  }
}

export function main(): void {
  const it = item(7);
  it.name += "!";
  Object(it).extra = 5;
  const copy = { ...it };
  copy.name += "?";
  const counted = new Counted();
  counted.up();
  Object(counted)[3] = "three";
  const other = { ...counted };
  other.count++;
  const target = { ...copy, z: 1 };
  Object.assign(target, it);
  target.z++;
  console.log(JSON.stringify(copy), JSON.stringify(other), JSON.stringify(target));
}

function item(id: number): { id: number; name: string } {
  return { id, name: `n${id}` };
}
