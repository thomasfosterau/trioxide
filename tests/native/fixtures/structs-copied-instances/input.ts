// Instances in objects and lists whose values are copied to what can hold anything.

class Form {
  values = 0;
  constructor(readonly name: string) {}
  set(value: number) {
    this.values = value;
    return this;
  }
}

interface Options {
  form: Form;
  size: number;
  parent?: Form;
}

function spread(options: Options, other: unknown) {
  // `form` can hold anything here.
  const copy: { form: unknown; size: number; parent?: unknown } = { ...options, size: 2 };
  const before = copy.form;
  copy.form = other;
  return [before, copy.form, copy.parent, copy.size];
}

function assign(options: Options, other: unknown) {
  const target: { form: unknown; size: number; parent: unknown } = { form: other, size: 0, parent: other };
  Object.assign(target, options);
  return [target.form, target.parent, target.size];
}

function take(options: Options, other: unknown) {
  let { form, parent = other }: { form: unknown; parent?: unknown } = options;
  const first = form;
  form = other;
  return [first, form, parent];
}

function takeFirst(all: [Form, number], other: unknown) {
  let [form, count]: [unknown, number] = all;
  const first = form;
  form = other;
  return [first, form, count];
}

function show(values: unknown[]): string {
  return values
    .map((value) => (value instanceof Form ? `${value.constructor.name}(${value.name}, ${value.values})` : JSON.stringify(value)))
    .join(' ');
}

export function main(): string {
  const lines: string[] = [];
  const form = new Form('a');
  const parent = new Form('b').set(7);
  const all: Options[] = [
    { form, size: 1 },
    { form, size: 1, parent },
  ];
  for (const options of all) {
    lines.push(show(spread(options, 'other')), show(assign(options, [1])), show(take(options, null)));
  }
  lines.push(show(takeFirst([form, 3], 'other')));
  // They are the same objects.
  const [copied] = spread(all[0]!, 0);
  form.set(4);
  lines.push(`${copied === form} ${show([copied])}`);
  return lines.join('\n');
}
