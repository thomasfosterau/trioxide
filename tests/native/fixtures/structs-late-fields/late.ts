import { Removable } from './removable.js';

class Query extends Removable {
  declare options: Record<string, unknown>;
  declare observers: string[];
  declare state: string;
  declare hash: string;
  constructor(hash: string, options: Record<string, unknown>) {
    super();
    this.setOptions(options);
    this.observers = [];
    this.hash = hash;
    this.state = 'idle';
  }
  setOptions(options: Record<string, unknown>): void {
    this.options = { ...options };
    if ('time' in options) this.setTime(options['time'] as number);
  }
  run(): string {
    this.state = 'busy';
    return this.state;
  }
}
class Early {
  declare first: number;
  declare second: number;
  constructor(swap: boolean) {
    if (swap) {
      this.b();
      this.a();
    } else {
      this.a();
      this.b();
    }
  }
  a(): void {
    this.first = 1;
  }
  b(): void {
    this.second = 2;
  }
}
class After extends Early {
  own = 'own';
  declare late: string;
  constructor(swap: boolean) {
    super(swap);
  }
  add(): this {
    this.late = 'late';
    return this;
  }
}
class Plain extends Early {
  constructor() {
    super(false);
  }
}
const kept: any[] = [];
function keep(it: any): any {
  kept.push(it);
  return it;
}
function show(it: any): void {
  console.log(Object.keys(it).join(), JSON.stringify(it), it);
}
export function late() {
  const one = new Query('one', { time: 5 });
  const two = new Query('two', {});
  show(one);
  show(two);
  console.log(two.gcTime, 'gcTime' in keep(two), Object.hasOwn(two, 'gcTime'), keep(two).gcTime);
  const seen = keep(two);
  console.log('gcTime' in seen);
  two.setTime(3);
  console.log('gcTime' in seen, seen.gcTime, Object.keys(seen).join());
  two.setTag();
  show(two);
  two.setTag('t');
  show(two);
  console.log(two.tag, seen.tag);
  one.link(two);
  seen.other = one;
  console.log(Object.keys(seen).join(), two.other === one, one.other === two, two.other.gcTime);
  const three = new Query('three', {});
  const face = keep(three);
  face.extra = 1;
  face.gcTime = 9;
  face.more = 2;
  three.setTag('x');
  delete face.extra;
  console.log(three.gcTime, three.grow(), face.gcTime, three.run());
  show(three);
  for (const key in face) console.log(key, face[key] === undefined);
  console.log(three.tag, face.tag, face.state, { ...face }, Object.entries(face).length);
  const four = new Query('four', {});
  keep(four);
  Object.assign(keep(four), { tag: 'assigned', zed: 1 });
  console.log(four.tag);
  show(four);
  for (const swap of [true, false]) {
    show(new Early(swap));
    show(new After(swap));
    show(new After(swap).add());
  }
  show(new Plain());
  let sum = 0;
  for (let i = 0; i < 10; i++) {
    const it = new Query('h', { time: i });
    sum += it.gcTime + (it.tag ? 1 : 0);
    it.run();
  }
  console.log(sum, kept.length);
  console.log(new Query('n', {}).grow());
}
