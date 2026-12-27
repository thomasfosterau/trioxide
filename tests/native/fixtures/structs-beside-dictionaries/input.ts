// Assignments to properties whose names are calculated: what the types of their objects say decides
// which other objects they can be about.

interface Meta {
  touched: boolean;
  count: number;
}

interface State {
  name: string;
  count: number;
  open: boolean;
  meta: Meta | null;
}

type Point = { x: number; y: number };
type Pair = { left: Meta; right: Meta };
type Paths<T> = keyof T & string;
type Cause = 'blur' | 'change';

const shown: unknown[] = [];

function show(label: string, value: unknown): void {
  shown.push(value);
  console.log(label, JSON.stringify(value), Object.keys(value as object).join());
}

class Form<T> {
  infos = {} as Record<Paths<T>, Meta>;
  partial: Partial<Record<Paths<T>, Meta | null>> = {};
  private errors: Record<string, string> = {};
  timers: Record<Cause, number | null> = { blur: null, change: null };
  state: State;

  constructor(name: string) {
    this.state = { name, count: 0, open: false, meta: null };
  }

  set(field: Paths<T>, meta: Meta): void {
    this.infos[field] = meta;
    this.partial[field] = meta.touched ? meta : null;
    this.state = { ...this.state, count: this.state.count + 1, meta };
  }

  fail(field: string, text: string): void {
    this.errors[field] = text;
    this.state = { ...this.state, open: !this.state.open };
  }

  clear(field: Paths<T>): void {
    delete this.errors[field];
    delete this.partial[field];
    delete this.infos[field as never];
  }

  time(cause: Cause, at: number): void {
    this.timers[cause] = at;
  }

  get messages(): string[] {
    return Object.keys(this.errors).map((it) => `${it}: ${this.errors[it]}`);
  }
}

// These do reach the objects.

function change<K extends keyof State>(state: State, key: K, value: State[K]): void {
  state[key] = value;
}

function scale(all: Record<string, number>, by: number): void {
  for (const key of Object.keys(all)) all[key] = all[key]! * by;
}

function fill(all: Record<string, Meta>, meta: Meta): void {
  for (const key in all) all[key] = meta;
}

function reset(meta: Meta, key: 'touched'): void {
  (meta[key] as boolean) = false;
}

function forget(options: { a?: number; b?: string }, key: 'a' | 'b'): void {
  delete options[key];
}

function assignAll(target: unknown): void {
  Object.assign(target as object, { name: 'assigned', count: 7 });
}

function toggle(all: { [name: string]: boolean | undefined }, name: string): void {
  all[name] = !all[name];
}

export function main(): void {
  const form = new Form<{ first: string; last: string }>('person');
  for (let i = 0; i < 4; i += 1) {
    form.set(i % 2 === 0 ? 'first' : 'last', { touched: i > 1, count: i });
    form.fail(`field${i}`, `message ${i}`);
  }
  show('state', form.state);
  show('form', form);
  show('infos', form.infos);
  form.clear('first');
  form.time('blur', 5);
  show('cleared', form);
  console.log(form.messages);

  const state: State = { name: 'a', count: 1, open: true, meta: { touched: true, count: 2 } };
  show('before', state);
  change(state, 'count', 41);
  change(state, 'name', 'b');
  change(state, 'meta', null);
  show('after', state);
  console.log(state.count + 1, state.name.length, state.meta);
  assignAll(state);
  show('assigned', state);
  console.log(state.count + 1, state.name.toUpperCase());

  const point: Point = { x: 1, y: 2.5 };
  show('point', point);
  scale(point, 3);
  show('scaled', point);
  console.log(point.x + point.y);

  const pair: Pair = { left: { touched: true, count: 1 }, right: { touched: true, count: 2 } };
  show('pair', pair);
  fill(pair, { touched: false, count: 9 });
  show('filled', pair);
  console.log(pair.left === pair.right, pair.left.count + pair.right.count);
  pair.left.touched = true;
  reset(pair.left, 'touched');
  show('reset', pair.right);

  const options: { a?: number; b?: string } = { a: 1, b: 'two' };
  show('options', options);
  forget(options, 'a');
  show('forgotten', options);
  console.log(options.a, 'a' in options, options.b?.length);

  const flags: { [name: string]: boolean | undefined } = { on: true };
  toggle(flags, 'on');
  toggle(flags, 'off');
  show('flags', flags);
  console.log(shown.length);
}
