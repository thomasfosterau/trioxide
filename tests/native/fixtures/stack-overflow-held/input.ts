// Functions that run again through what holds a closure still check the stack's depth.
const lines: string[] = [];
class Box {
  handler: (n: number) => number = (n) => n;
  run(n: number): number {
    return this.handler(n) + 1;
  }
}
const box = new Box();
function start(n: number): number {
  const f = box.handler;
  return f(n) + 1;
}
function each(n: number, f: (n: number) => number): number {
  return f(n) + 1;
}
function start2(n: number): number {
  return each(n, box.handler);
}
let held: (n: number) => number = (n) => n;
function start3(n: number): number {
  return held(n) + 1;
}
const table = { go: (n: number): number => n };
function start4(n: number): number {
  return table.go(n) + 1;
}
class Node2 {
  next: Node2 | null = null;
  depth(): number {
    return this.next === null ? 0 : 1 + this.next.depth();
  }
}
const ring = new Node2();
ring.next = ring;
function attempt(name: string, f: () => number): void {
  try {
    lines.push(`${name}: ${f()}`);
  } catch (e) {
    lines.push(`${name}: ${(e as Error).message}`);
  }
}
const list = [1];
function lists(n: number): number {
  let t = 0;
  for (const x of list) t += list.map((y) => lists(y + n)).length;
  return t;
}
class T {
  toString(): string {
    return `${this}`;
  }
}
class G {
  get v(): number {
    return this.v + 1;
  }
}

export function main(): string {
  box.handler = (n) => start(n);
  attempt('field', () => start(1));
  box.handler = (n) => box.run(n);
  attempt('method', () => box.run(1));
  box.handler = (n) => start2(n);
  attempt('passed', () => start2(1));
  held = (n) => start3(n);
  attempt('variable', () => start3(1));
  table.go = (n) => start4(n);
  attempt('table', () => start4(1));
  attempt('ring', () => ring.depth());

  attempt('lists', () => lists(1));
  attempt('text', () => String(new T()).length);
  attempt('getter', () => new G().v);
  return lines.join('\n');
}
