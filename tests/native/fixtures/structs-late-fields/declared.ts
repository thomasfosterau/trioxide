// A declaration without a value makes the field `undefined`, even if `super()` assigned it.
const seen: string[] = [];
const look = (it: any) => seen.push(Object.keys(it).join());
class A {
  a = 1;
  shown = look(this);
  b!: number;
  c = 2;
  d?: string;
  constructor() {
    this.b = 3;
    look(this);
  }
}
class B {
  x = 1;
  constructor() {
    look(this);
    this.go();
    look(this);
  }
  go() {}
}
class C extends B {
  y?: number;
  z = 4;
  w!: string;
  go() {
    this.w = 'early';
  }
}
class E extends C {
  y2?: number;
  go() {
    super.go();
    this.x++;
  }
}
export function declared() {
  new A().d = 'd';
  const c = new C();
  look(c);
  c.y = 1;
  look(c);
  seen.push(String(c.w), String((c as any).y));
  const e = new E();
  look(e);
  e.y2 = 5;
  seen.push(JSON.stringify(e as any), String(e.w), String(e.x + e.z));
  console.log(seen.join('\n'));
}
