// Functions among the arguments of `super(…)` that use `this`, which is there once it returns.
class Sched {
  constructor(private action: number, public now: () => number) {}
  tick(): number { return this.now() + this.action; }
}
class Virtual extends Sched {
  frame = 0;
  constructor(a: number, public max = 5) { super(a, () => this.frame); }
  step(): number { this.frame++; return this.tick(); }
}
class Eager { seen: number | string; constructor(read: () => number) { try { this.seen = read(); } catch (error) { this.seen = (error as Error).message; } } }
class Late extends Eager { frame = 3; constructor() { super(() => this.frame); } }
class Wrapped extends Error { code = 4; read: () => number; constructor(m: string) { super(m); this.read = () => this.code; } }
export function main(): void {
  const v = new Virtual(2); v.step();
  console.log(v.step(), v.max, JSON.stringify(v), Object.keys(v).join());
  console.log(new Late().seen, new Late().frame, new Wrapped("x").read());
}
