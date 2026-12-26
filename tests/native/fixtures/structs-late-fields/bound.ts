// Methods that instances bind to themselves are properties of their own, also of those that code
// which doesn't know the class has.
class Base {
  n = 1;
  constructor() {
    this.get = this.get.bind(this);
    this.bindMore();
  }
  get(add = 0): number {
    return this.n + add;
  }
  bindMore(): void {}
}
class Sub extends Base {
  m = 2;
  declare late: number;
  constructor(private bindsLater: boolean) {
    super();
    if (!bindsLater) this.other = this.other.bind(this);
    this.m++;
  }
  override bindMore(): void {
    this.again = this.again.bind(this);
  }
  again(): string {
    return `again ${this.n}`;
  }
  other(): number {
    return this.m;
  }
  bindOther(): void {
    this.other = this.other.bind(this);
  }
  add() {
    this.late = 5;
  }
}
function use(a: Base): number {
  let s = 0;
  for (let i = 0; i < 3; i++) s += a.get(i);
  return s;
}
class Mixed {
  a = 1;
  b: number;
  constructor(b: number) {
    this.a = 2;
    this.run = this.run.bind(this);
    this.b = b;
  }
  run() {
    return this.a + this.b;
  }
}
export function bound(): void {
  const show = (it: any) => {
    console.log(Object.keys(it).join(), JSON.stringify(it), it);
  };
  const a = new Base(),
    b = new Sub(false),
    c = new Sub(true),
    d = new Mixed(4);
  console.log(use(a), use(b), b.other(), c.other(), b.again(), d.run());
  for (const it of [a, b, c]) show(it);
  show(d);
  const x: any = b;
  const get = x.get,
    again = x.again;
  b.n = 10;
  console.log(get(5), again(), x.get === get, x.get.name, x.get.length, Object.hasOwn(x, 'other'));
  const y: any = c;
  console.log('other' in y, Object.hasOwn(y, 'other'));
  c.bindOther();
  c.add();
  show(y);
  show(c);
  c.m = 7;
  const o = y.other;
  console.log(o(), b.get(1));
  const typed = d.run;
  console.log(typed(), typed === (d as any).run);
  let sum = 0;
  for (let i = 0; i < 2000; i++) {
    const it = new Sub(i % 2 === 0);
    sum += (it as any).get(i);
  }
  console.log(sum);
}
