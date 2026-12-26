// Signals and effects that link to each other, as reactive libraries keep them.

interface Link {
  version: number;
  dep: Node;
  sub: Node;
  prevDep: Link | undefined;
  nextDep: Link | undefined;
  prevSub: Link | undefined;
  nextSub: Link | undefined;
}
interface Node {
  deps?: Link;
  depsTail?: Link;
  subs?: Link;
  subsTail?: Link;
  flags: number;
}
interface Signal extends Node {
  value: number;
  compute: (() => number) | undefined;
}
interface Effect extends Node {
  notify(): void;
}

const DIRTY = 1;
const EFFECT = 2;

let active: Node | undefined;
let cycle = 0;
const queue: Effect[] = [];

function link(dep: Node, sub: Node): void {
  const prevDep = sub.depsTail;
  if (prevDep !== undefined && prevDep.dep === dep) return;
  const nextDep = prevDep !== undefined ? prevDep.nextDep : sub.deps;
  if (nextDep !== undefined && nextDep.dep === dep) {
    nextDep.version = cycle;
    sub.depsTail = nextDep;
    return;
  }
  const prevSub = dep.subsTail;
  const it: Link = { version: cycle, dep, sub, prevDep, nextDep, prevSub, nextSub: undefined };
  sub.depsTail = it;
  dep.subsTail = it;
  if (nextDep !== undefined) nextDep.prevDep = it;
  if (prevDep !== undefined) prevDep.nextDep = it;
  else sub.deps = it;
  if (prevSub !== undefined) prevSub.nextSub = it;
  else dep.subs = it;
}

function propagate(first: Link | undefined): void {
  for (let it = first; it !== undefined; it = it.nextSub) {
    const { sub } = it;
    if ((sub.flags & DIRTY) !== 0) continue;
    sub.flags |= DIRTY;
    if ((sub.flags & EFFECT) !== 0) queue.push(sub as Effect);
    else propagate(sub.subs);
  }
}

function signal(value: number, compute?: () => number): Signal {
  return { value, compute, flags: DIRTY };
}

function get(it: Signal): number {
  if (active !== undefined) link(it, active);
  if (it.compute !== undefined && (it.flags & DIRTY) !== 0) {
    const before = active;
    active = it;
    it.depsTail = undefined;
    it.flags &= ~DIRTY;
    it.value = it.compute();
    active = before;
  }
  return it.value;
}

function set(it: Signal, value: number): void {
  it.value = value;
  cycle += 1;
  propagate(it.subs);
  for (const effect of queue) effect.notify();
  queue.length = 0;
}

/** Its own function uses the object, which is made after that. */
function effect(run: () => void): Effect {
  const it: Effect = {
    flags: EFFECT,
    notify: () => {
      const before = active;
      active = it;
      it.depsTail = undefined;
      it.flags &= ~DIRTY;
      run();
      active = before;
    },
  };
  it.notify();
  return it;
}

export function main(): void {
  let seen = 0;
  let runs = 0;
  const first = signal(1);
  const second = signal(2);
  const sum = signal(0, () => get(first) + get(second));
  const double = signal(0, () => get(sum) * 2);
  effect(() => {
    seen += get(double);
    runs += 1;
  });
  effect(() => {
    if (get(first) > 2) seen += get(second);
  });
  for (let i = 0; i < 5; i++) {
    set(first, i);
    set(second, i * 10);
    console.log(i, seen, runs, get(double), queue.length, cycle);
  }
}
