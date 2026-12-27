// Taking a getter's value apart with the object runs the getter of the class it is of.

class Store {
  private values: number[] = [];
  name = 'store';
  get size() { return this.values.length; }
  get last(): number | undefined { return this.values[this.values.length - 1]; }
  get list() { return this.values; }
  add(v: number) { this.values.push(v); return this; }
  describe() {
    const { size, name, last } = this;
    return `${name}:${size}:${last}`;
  }
}
class Big extends Store { override get size() { return super.size * 10; } }
class Holder { constructor(public store: Store | undefined) {} get current() { return this.store; } }
class Scores { all: number[] = []; get best(): number | undefined { return this.all[0]; } }
function make(): Store { return new Store().add(5); }
export function main() {
  const s = new Store().add(1).add(2);
  const { size, list, name: label } = s;
  list.push(9);
  console.log(size, list.length, label, s.describe(), new Big().add(3).describe());
  for (const it of [s, new Big().add(4)]) { const { size: n } = it; console.log(n); }
  const { best = 7 } = new Scores(); console.log(best);
  const { size: m } = make(); console.log(m);
  const h = new Holder(s); const { current } = h; console.log(current?.size);
  const none = new Holder(undefined); const { current: c } = none; console.log(c);
  try { const { size } = c as Store; console.log(size); } catch (e) { console.log(String(e)); }
  const other: any = s; const { size: z } = other; console.log(z);
}
