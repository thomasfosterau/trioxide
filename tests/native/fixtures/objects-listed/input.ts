// `Object.keys`, `Object.values` and `Object.entries` of objects whose properties are always the
// same.

interface Meta {
  isTouched: boolean;
  errors: string[];
}

interface State {
  meta: Record<string, Meta>;
  count: number;
}

function touch(state: State, isTouched: boolean): State {
  const { meta } = state;
  const errors = isTouched ? ['late'] : [];
  return { ...state, meta: { ...meta, age: { ...meta.age!, isTouched, errors } }, count: state.count + 1 };
}

function summary(state: State): string {
  const metas = Object.values(state.meta);
  const errors = metas.flatMap((meta) => meta.errors);
  return `${metas.some((meta) => meta.isTouched)} ${errors.join()} ${metas.length} ${state.count}`;
}

function states(): void {
  let state: State = {
    meta: { name: { isTouched: false, errors: ['short'] }, age: { isTouched: false, errors: [] } },
    count: 0,
  };
  console.log(summary(state));
  state = touch(state, true);
  console.log(summary(state), summary(touch(state, false)));
  for (const [name, meta] of Object.entries(state.meta)) console.log(name, meta.isTouched, meta.errors.length);
  console.log(Object.keys(state.meta).join('/'), Object.keys(state.meta).length);
}

// Written in another order, or with a property more.
function orders(isOther: boolean): void {
  const point: { x: number; y: number } = isOther ? { y: 1, x: 2 } : { x: 3, y: 4 };
  console.log(Object.keys(point).join(), Object.values(point).join(), Object.entries(point).join(';'));
  const size: { width: number; height?: number } = isOther ? { width: 1 } : { width: 2, height: 3 };
  console.log(Object.keys(size).join(), Object.values(size).join(), Object.entries(size).join(';'));
  const given: { width: number; height?: number | undefined } = { width: 1, height: isOther ? 2 : undefined };
  console.log(Object.keys(given).length, Object.values(given).length, Object.values(given)[1]);
}

// Properties of several types, numbers as names, and none.
function kinds(): void {
  const mixed = { text: 'a', number: 1, isTrue: true, nothing: null, list: [1, 2] };
  console.log(Object.values(mixed), Object.entries(mixed).length, Object.keys(mixed));
  const numbers = { b: 'b', 2: 'two', 1: 'one' };
  console.log(Object.keys(numbers), Object.values(numbers), Object.entries(numbers));
  const empty = {};
  console.log(Object.keys(empty), Object.values(empty), Object.entries(empty));
  const parts = { a: { x: 1, only: true }, b: { x: 2, other: 'b' } };
  console.log(Object.values(parts).map((it) => it.x), 'only' in parts.b, Object.values(parts));
  const steps = { double: (it: number) => it * 2, next: (it: number) => it + 1 };
  console.log(Object.values(steps).reduce((value, step) => step(value), 5), Object.keys(steps));
}

// The list is a copy, and what changes later isn't in it.
function changes(): void {
  const counts = { a: 1, b: 2 };
  const before = Object.values(counts);
  const entries = Object.entries(counts);
  counts.a = 10;
  entries[1]![1] = 5;
  before.push(3);
  console.log(before, entries, Object.values(counts), counts);
  let calls = 0;
  const make = () => {
    calls += 1;
    return { a: calls, b: calls };
  };
  console.log(Object.values(make()), Object.keys(make()), calls);
}

// Something else gives the object properties, or takes them away.
function others(name: string): void {
  const more: Record<string, number> = { a: 1, b: 2 };
  more[name] = 3;
  console.log(Object.values(more), Object.keys(more));
  const less: { a?: number; b: number } = { a: 1, b: 2 };
  delete less.a;
  console.log(Object.values(less), Object.keys(less));
  const loose: any = { a: 1, b: 2 };
  loose.c = name;
  console.log(Object.values(loose), Object.entries(loose));
  const missing: { a: number } | undefined = name === 'c' ? undefined : { a: 1 };
  try {
    console.log(Object.values(missing!));
  } catch (error) {
    console.log((error as Error).message);
  }
}

export function main(): void {
  states();
  orders(false);
  orders(true);
  kinds();
  changes();
  others('c');
}
