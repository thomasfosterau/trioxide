// Tagged unions whose variants have values of different types in properties of one name.

type Expr =
  | { kind: 'num'; value: number }
  | { kind: 'text'; value: string }
  | { kind: 'neg'; value: Expr }
  | { kind: 'sum'; value: Expr[] }
  | { kind: 'let'; name: string; value: Expr; body: Expr }
  | { kind: 'var'; name: string };

const num = (value: number): Expr => ({ kind: 'num', value });

function evaluate(it: Expr, scope: Map<string, number>): number {
  switch (it.kind) {
    case 'num':
      return it.value;
    case 'text':
      return it.value.length;
    case 'neg':
      return -evaluate(it.value, scope);
    case 'sum': {
      let sum = 0;
      for (const part of it.value) sum += evaluate(part, scope);
      return sum + it.value.length / 100;
    }
    case 'let': {
      const value = evaluate(it.value, scope);
      const inner = new Map(scope).set(it.name, value);
      return evaluate(it.body, inner);
    }
    case 'var':
      return scope.get(it.name) ?? NaN;
  }
}

function show(it: Expr): string {
  if (it.kind === 'num' || it.kind === 'text') return `${it.value}`;
  if (it.kind === 'neg') return `-(${show(it.value)})`;
  if (it.kind !== 'sum') {
    return it.kind === 'let' ? `let ${it.name} = ${show(it.value)} in ${show(it.body)}` : it.name;
  }
  return it.value.map((part) => show(part)).join(' + ');
}

const program: Expr = {
  kind: 'let',
  name: 'x',
  value: { kind: 'sum', value: [num(1), num(2.5), { kind: 'text', value: 'four' }] },
  body: { kind: 'neg', value: { kind: 'sum', value: [{ kind: 'var', name: 'x' }, num(-0)] } },
};

// Reducers, with a case for several variants, `default`, and an action without a payload.
type Action =
  | { type: 'add'; payload: { id: number; title: string } }
  | { type: 'remove'; payload: number }
  | { type: 'toggle'; payload: number }
  | { type: 'rename'; payload: { from: string; to: string } }
  | { type: 'filter'; payload: string }
  | { type: 'done'; payload: boolean }
  | { type: 'clear' };
interface State {
  items: { id: number; title: string; done: boolean }[];
  log: string[];
}

function reduce(state: State, action: Action): State {
  const log = [...state.log, action.type];
  switch (action.type) {
    case 'add': {
      const { id, title } = action.payload;
      return { items: [...state.items, { id, title, done: false }], log };
    }
    case 'remove':
      return { items: state.items.filter((it) => it.id !== action.payload), log };
    case 'toggle':
      return {
        items: state.items.map((it) => (it.id === action.payload ? { ...it, done: !it.done } : it)),
        log,
      };
    case 'rename': {
      const { payload } = action;
      const items = state.items.map((it) => (it.title === payload.from ? { ...it, title: payload.to } : it));
      return { items, log };
    }
    case 'filter':
      return { items: state.items.filter((it) => it.title.includes(action.payload)), log };
    case 'done':
      return { items: state.items.filter((it) => it.done === action.payload), log };
    default:
      return { items: [], log };
  }
}

const actions: Action[] = [
  { type: 'add', payload: { id: 1, title: 'one' } },
  { type: 'add', payload: { id: 2, title: 'two' } },
  { type: 'add', payload: { id: 3, title: 'three' } },
  { type: 'toggle', payload: 2 },
  { type: 'rename', payload: { from: 'one', to: 'uno' } },
  { type: 'remove', payload: 3 },
  { type: 'filter', payload: 'o' },
  { type: 'done', payload: false },
];

// Two variants that a place doesn't tell apart, and one that no place tells apart.
type Shape = { tag: 'circle'; size: number } | { tag: 'square'; size: number } | { tag: 'named'; size: string } | { tag: 'free'; size: number[] };
const shapes: Shape[] = [
  { tag: 'circle', size: 2 },
  { tag: 'square', size: 3 },
  { tag: 'named', size: 'large' },
  { tag: 'free', size: [1, 2] },
];
function area(it: Shape): string {
  switch (it.tag) {
    case 'circle':
    case 'square':
      return (it.size * it.size).toFixed(1);
    case 'named':
      return it.size.toUpperCase();
  }
  return it.size.join('x');
}

type Either = { side: 'left'; at: number } | { side: 'right'; at: string };
const eithers: Either[] = [{ side: 'left', at: 1 }, { side: 'right', at: 'one' }];
const looked = (it: Either) => typeof it.at;

// Written as JSON and printed, which show the names of the properties.
type Message = { to: 'one'; body: number } | { to: 'all'; body: string[] } | { to: 'none'; body: null; why: string };
const messages: Message[] = [{ to: 'one', body: 1 }, { to: 'all', body: ['a', 'b'] }, { to: 'none', body: null, why: 'late' }];
const count = (it: Message) => (it.to === 'one' ? it.body + 1 : it.to === 'all' ? it.body.length : it.why.length);

// Properties that change, and one that a call could.
type Cell = { state: 'empty'; held: undefined } | { state: 'full'; held: number } | { state: 'many'; held: number[] };
function fill(cell: Cell): string {
  if (cell.state === 'full') {
    cell.held = cell.held * 2;
    cell.held += 1;
    return `${cell.held}`;
  }
  if (cell.state === 'many') {
    cell.held.push(3);
    return cell.held.join();
  }
  return `${cell.held}`;
}

type Box = { how: 'n'; what: number } | { how: 's'; what: string };
function turn(box: Box, change: (box: Box) => void): string {
  if (box.how === 'n') {
    const before = box.what.toFixed(1);
    change(box);
    return `${before} ${typeof box.what}`;
  }
  return box.what;
}

// Copied, taken apart, looked for with `in`, and used by code that knows no types.
type Item = { is: 'a'; data: number } | { is: 'b'; data: string } | { is: 'c' };
const items: Item[] = [{ is: 'a', data: 1 }, { is: 'b', data: 'two' }, { is: 'c' }];
const copies = items.map((it) => ({ ...it, copied: true }));
const has = (it: Item) => 'data' in it;
type Loose = { is: 'x'; free: number } | { is: 'y'; free: string };
const loose: Loose[] = [{ is: 'x', free: 1 }, { is: 'y', free: 'two' }];
const untyped = (it: any) => Object.entries(it).map(([name, value]) => `${name}=${value}`).join();

// Functions and instances.
class Point {
  constructor(readonly x: number, readonly y: number) {}
  length() {
    return Math.hypot(this.x, this.y);
  }
}
type Job = { do: 'call'; with: () => string } | { do: 'measure'; with: Point } | { do: 'wait'; with: number };
const jobs: Job[] = [{ do: 'call', with: () => 'called' }, { do: 'measure', with: new Point(3, 4) }, { do: 'wait', with: 5 }];
function run(job: Job): string | number {
  if (job.do === 'call') return job.with();
  if (job.do === 'measure') return job.with.length();
  return job.with;
}

// In closures, loops, and a property of a property.
class Holder {
  constructor(public current: Expr) {}
  size(): number {
    if (this.current.kind === 'sum') return this.current.value.length;
    if (this.current.kind === 'num') return this.current.value;
    return -1;
  }
}
function later(it: Expr): () => string {
  if (it.kind === 'num') return () => (it.value + 1).toFixed(2);
  if (it.kind === 'text') return () => it.value.trim();
  return () => it.kind;
}
function depth(it: Expr): number {
  let steps = 0;
  while (it.kind === 'neg') {
    it = it.value;
    steps++;
  }
  return it.kind === 'num' ? steps + it.value : steps;
}

// What holds the object can hold another one after a call or an assignment.
type Token = { is: 'digit'; of: number } | { is: 'word'; of: string } | { is: 'end'; of: undefined };
class Tokens {
  current: Token = { is: 'end', of: undefined };
  #at = 0;
  constructor(readonly all: Token[]) {
    this.next();
  }
  next() {
    this.current = this.all[this.#at++] ?? { is: 'end', of: undefined };
  }
  pair(): string {
    if (this.current.is === 'digit') {
      const first = this.current.of;
      this.next();
      return `${first} ${typeof this.current.of}`;
    }
    return 'no digit';
  }
}
type Link = { on: 'text'; it: string } | { on: 'more'; it: Link };
function second(link: Link): string {
  if (link.on === 'more') {
    link = link.it;
    return `${typeof link.it} ${link.on}`;
  }
  return link.it;
}

export function main() {
  console.log(evaluate(program, new Map()), show(program));
  console.log(JSON.stringify(actions.reduce(reduce, { items: [], log: [] })));
  console.log(reduce({ items: [], log: ['x'] }, { type: 'clear' }).log.join());
  console.log(shapes.map(area).join(), eithers.map(looked).join());
  console.log(JSON.stringify(messages), messages.map(count).join());
  console.log(messages);
  const cells: Cell[] = [{ state: 'empty', held: undefined }, { state: 'full', held: 4 }, { state: 'many', held: [1, 2] }];
  console.log(cells.map(fill).join(' '), cells.map(fill).join(' '));
  const change = (box: Box) => void Object.assign(box, { how: 's', what: 'changed' });
  console.log(turn({ how: 'n', what: 2 }, change), turn({ how: 's', what: 'as it was' }, change));
  console.log(JSON.stringify(copies), items.map(has).join(), loose.map(untyped).join(' '));
  console.log(jobs.map(run).join());
  console.log([new Holder(num(7)), new Holder({ kind: 'sum', value: [num(1)] }), new Holder({ kind: 'var', name: 'y' })].map((it) => it.size()).join());
  console.log([num(1), { kind: 'text', value: ' b ' } as Expr, program].map((it) => later(it)()).join());
  console.log(depth({ kind: 'neg', value: { kind: 'neg', value: num(0.5) } }), depth(program));
  console.log(new Tokens([{ is: 'digit', of: 1 }, { is: 'word', of: 'a' }]).pair(), new Tokens([{ is: 'digit', of: 1 }]).pair(), new Tokens([]).pair());
  console.log(second({ on: 'text', it: 'one' }), second({ on: 'more', it: { on: 'text', it: 'two' } }));
  console.log(second({ on: 'more', it: { on: 'more', it: { on: 'text', it: 'two' } } }));
}
