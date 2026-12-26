// Objects of one kind that don't all have the same properties, which are Rust enums.

type Shape =
  | { readonly kind: 'circle'; readonly radius: number; readonly label: string }
  | { readonly kind: 'square'; readonly side: number; readonly label: string }
  | { readonly kind: 'polygon'; readonly points: readonly number[]; readonly label: string; readonly closed: boolean }
  | { readonly kind: 'empty'; readonly label: string };

function shapes(): Shape[] {
  return [
    { kind: 'circle', radius: 2, label: 'c' },
    { kind: 'square', side: 3, label: 's' },
    { kind: 'polygon', points: [1, 2, 3], label: 'p', closed: true },
    { label: 'e', kind: 'empty' },
    { kind: 'circle', label: 'second', radius: 0.5 },
  ];
}

function area(shape: Shape): number {
  switch (shape.kind) {
    case 'circle':
      return shape.radius * shape.radius * 3;
    case 'square':
      return shape.side ** 2;
    case 'polygon':
      return shape.points.length;
    case 'empty':
      return 0;
  }
}

/** Properties that an object doesn't have are `undefined`. */
function anyOf(shape: Shape): string {
  const all = shape as { radius?: number; side?: number; points?: readonly number[]; closed?: boolean };
  return `${all.radius}|${all.side}|${all.points?.length}|${all.closed}`;
}

/** Destructuring reads properties of every variant. */
function described(shape: Shape): string {
  const { kind, label } = shape;
  const { side = -1 } = shape as { side?: number };
  return `${label}:${kind.toUpperCase()}:${side}`;
}

type Expr =
  | { type: 'lit'; value: number }
  | { type: 'neg'; arg: Expr }
  | { type: 'bin'; op: '+' | '*'; left: Expr; right: Expr };

function evaluate(it: Expr): number {
  if (it.type === 'lit') return it.value;
  if (it.type === 'neg') return -evaluate(it.arg);
  const left = evaluate(it.left);
  const right = evaluate(it.right);
  return it.op === '+' ? left + right : left * right;
}

/** The argument is evaluated in the literal's order, before the object is made. */
const log: string[] = [];
function noted(name: string, it: Expr): Expr {
  log.push(name);
  return it;
}

/** What something assigns later stays apart from the variants. */
type Task = { state: 'waiting'; id: number; tries: number } | { state: 'done'; id: number; result: string; tries: number };

function run(tasks: Task[]): string {
  const out: Task[] = [];
  for (const task of tasks) {
    task.tries++;
    out.push(task.state === 'waiting' ? { state: 'done', id: task.id, result: `r${task.id}`, tries: task.tries } : task);
  }
  return out.map((it) => (it.state === 'done' ? `${it.id}${it.result}${it.tries}` : 'waiting')).join();
}

/** The property that tells them apart changes, so nothing can go by what it was at first. */
type Light = { color: 'red'; seconds: number } | { color: 'green'; until?: string };

function lights(): string {
  const light: { color: 'red' | 'green'; seconds?: number; until?: string } = { color: 'red', seconds: 3 };
  const other: Light = { color: 'green', until: 'noon' };
  const both = [light, other as { color: 'red' | 'green'; seconds?: number; until?: string }];
  light.color = 'green';
  return both.map((it) => `${it.color}${it.seconds}${it.until}`).join();
}

/** Without a property that tells them apart. */
type Found = { text: string; from: number; to: number } | { list: string[]; size: number; name: string; deep: boolean };

function found(which: boolean): Found {
  return which ? { text: 'abc', from: 1, to: 2 } : { list: ['x', 'y'], size: 2, name: 'n', deep: false };
}

/** Two shapes with the same tag, and a tag that two literals choose. */
type Message = { type: 'text' | 'html'; body: string; lang?: string } | { type: 'close'; code: number };

function messages(isHtml: boolean): Message[] {
  return [
    { type: 'text', body: 'hi' },
    { type: 'text', body: 'hallo', lang: 'de' },
    { type: isHtml ? 'html' : 'text', body: '<b>' },
    { type: 'close', code: 1000 },
  ];
}

function message(it: Message): string {
  return it.type === 'close' ? `close ${it.code}` : `${it.type} ${it.body} ${it.lang}`;
}

type Action = { type: 'add'; item: { name: string; count: number } } | { type: 'clear' } | { type: 'remove'; name: string };

export function main(): void {
  const all = shapes();
  console.log(all.map(area).join(), all.map(anyOf).join(' '), all.map(described).join(' '));
  console.log(all);
  console.log(JSON.stringify(all));
  console.log(all[0] === all[0], all[0].kind === all[4].kind, all[2].label);

  const lit = (value: number): Expr => ({ type: 'lit', value });
  const expr: Expr = {
    type: 'bin',
    right: noted('right', { type: 'neg', arg: lit(4) }),
    op: '*',
    left: noted('left', { type: 'bin', op: '+', left: lit(1), right: lit(2) }),
  };
  console.log(evaluate(expr), log.join());
  console.log(run([{ state: 'waiting', id: 1, tries: 0 }, { state: 'done', id: 2, result: 'x', tries: 4 }]));
  console.log(lights());

  console.log(JSON.stringify(expr), JSON.stringify(lit(1)));

  // As deep as this, both run out of stack.
  let deep = lit(1);
  for (let index = 0; index < 1_000_000; index++) deep = { type: 'neg', arg: deep };
  try {
    console.log(JSON.stringify(deep).length);
  } catch (error) {
    console.log(error instanceof RangeError);
  }

  for (const which of [true, false]) {
    const it = found(which);
    if ('text' in it) console.log(it.text, it.from + it.to);
    else console.log(it.list.join('+'), it.size, it.name, it.deep);
  }

  for (const isHtml of [true, false]) console.log(messages(isHtml).map(message).join(', '));
  console.log(messages(true));

  let count = 0;
  const actions: Action[] = [
    { type: 'add', item: { name: 'a', count: 2 } },
    { type: 'remove', name: 'a' },
    { type: 'clear' },
  ];
  for (const action of actions) {
    switch (action.type) {
      case 'add':
        count += action.item.count;
        break;
      case 'remove':
        count -= action.name.length;
        break;
      default:
        count *= 10;
    }
  }
  console.log(count, JSON.stringify(actions, null, 1));
}
