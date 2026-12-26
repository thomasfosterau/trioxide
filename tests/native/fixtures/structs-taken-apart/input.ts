// Constants that a pattern gives properties of an object. What nothing assigns stays in the object
// while the constants are used, also if the program forgets the object meanwhile.

interface Entry {
  id: any;
  values: any;
  next: Entry | null;
  weight: number;
  label: string;
  visits: any;
}

const parsed = (text: string): any => JSON.parse(text);

function entry(id: any, next: Entry | null): Entry {
  return { id, values: parsed(`{ "of": ["${id}"] }`), next, weight: id.length, label: `<${id}>`, visits: 0 };
}

let head: Entry | null = entry('a', entry('b', entry('c', null)));

const forget = (): number => {
  head = null;
  return 1;
};

function first(): unknown {
  if (!head) return 'none';
  const { id, values, next, label } = head;
  const forgotten = forget();
  values.of.push(forgotten);
  return [id, values, next?.id, label, head];
}

function walked(start: Entry | null): unknown[] {
  const seen: unknown[] = [];
  let current = start;
  while (current) {
    const { id, values, next, weight, visits } = current;
    current.visits = [visits, id];
    current = next;
    seen.push(id, values.of.length, weight, visits, next && next.visits);
  }
  return seen;
}

function lookup(entries: Entry[], from: number): unknown {
  const found = entries[from];
  const { id, values, next } = found;
  entries.length = 0;
  const later = () => [id, next?.label];
  return [id, values, later(), entries.length];
}

function* steps(start: Entry): Generator<unknown> {
  const { id, values, next } = start;
  yield id;
  yield values;
  yield next?.id;
}

async function waited(start: Entry): Promise<unknown> {
  const { id, values } = start;
  await null;
  return [id, values];
}

function missing(start: Entry | null): unknown {
  try {
    const { id, values } = start as Entry;
    return [id, values];
  } catch (error) {
    return String(error);
  }
}

function changed(start: Entry): unknown {
  const { visits, id } = start;
  start.visits = 'changed';
  return [visits, id, start.visits];
}

export async function main(): Promise<unknown[]> {
  const list = (): Entry => entry('x', entry('yy', null));
  const again = list();
  return [
    first(),
    first(),
    walked(again),
    walked(again),
    lookup([list(), list()], 1),
    [...steps(list())],
    await waited(list()),
    missing(list()),
    missing(null),
    changed(again),
  ];
}
