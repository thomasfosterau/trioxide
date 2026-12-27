// Dictionaries and objects with fixed properties that go to the same listeners, lists and
// variables. The types of what is assigned to say which of them are the dictionaries.
interface State {
  count: number;
  total: number;
  open: boolean;
}

interface Meta {
  touched: boolean;
}

const listeners: ((value: unknown) => void)[] = [];

function emit(value: unknown): void {
  for (const listener of listeners) listener(value);
}

function step(state: State, by: number): State {
  return { count: state.count + 1, total: state.total + by / 2, open: !state.open };
}

function note(all: Record<string, string>, field: string, text: string): void {
  all[field] = text;
}

function touch(all: Record<string, Meta>, field: string): void {
  all[field] = { touched: !all[field]?.touched };
}

function lengths(all: Record<string, string>): number {
  let sum = 0;
  for (const name in all) sum += all[name]!.length;
  return sum;
}

function pick(from: State | Record<string, string>, name: string): unknown {
  return (from as Record<string, unknown>)[name];
}

// Both can be the dictionary here, so both are.
function shared(is: boolean): string {
  const chosen: Record<string, number> = is ? {} : { a: 1, b: 2 };
  for (const name of ['a', 'c']) chosen[name] = (chosen[name] ?? 0) + 5;
  return JSON.stringify(chosen);
}

// Nothing says what these hold.
function loose(value: any, key: string): string {
  value[key] = key;
  return JSON.stringify(value);
}

export function main(): void {
  const errors: Record<string, string> = {};
  const metas: Record<string, Meta> = {};
  let state: State = { count: 0, total: 0, open: false };
  listeners.push((it) => {
    console.log(Object.keys(it as object).join(), JSON.stringify(it));
  });
  emit(state);
  emit(errors);
  emit(metas);
  for (const [at, name] of ['name', 'count', 'open', 'name'].entries()) {
    state = step(state, at);
    note(errors, name, `${name} ${at}`);
    touch(metas, name);
    emit(state);
    emit(errors);
    emit(metas);
    console.log(state.count + 1, state.total * 2, state.open, errors.count, metas.name?.touched);
  }
  delete errors.open;
  delete metas['name'];
  emit(errors);
  emit(metas);
  console.log(lengths(errors), 'count' in errors, 'open' in errors, Object.keys(metas).length);
  console.log(pick(state, 'count'), pick(errors, 'count'), pick(state, 'none'));

  const both: (State | Record<string, string>)[] = [state, errors];
  console.log(both.map((it) => Object.values(it).join('+')).join(' '));
  console.log(shared(true), shared(false));
  console.log(loose({}, 'x'), loose({ y: 1 }, 'y'), loose(step(state, 1), 'total'));
}
