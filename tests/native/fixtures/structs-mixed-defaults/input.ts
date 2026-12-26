// Unions of objects and primitive values with default values and logical assignments.

interface Box {
  size: number;
  tag: string;
}

type Label = string | Box;

const show = (it: Label | number | null | undefined): string => {
  if (it === undefined || it === null) return String(it);
  return typeof it === 'object' ? `${it.tag}:${it.size}` : `${typeof it} ${it}`;
};

function text(options: { label?: Label; count: number }): string {
  const { label = 'none', count } = options;
  return `${show(label)} ${count}`;
}

let made = 0;
const box = (size: number): Box => ({ size, tag: `box ${++made}` });

function object(options: { label?: string; count: number }): string {
  const { label = box(options.count), count } = options;
  return typeof label === 'string' ? `${label.length} ${count}` : `${label.tag} ${label.size + count}`;
}

function pair(count: number): string {
  const all: (Label | number)[] = count % 2 ? [box(count), 'text'] : [];
  const [first = 7, second = box(count * 10), third = 'third'] = all;
  return [first, second, third].map(show).join(', ');
}

// `null` isn't replaced.
function nulls(options: { label?: Label | null }): string {
  const { label = 'none' } = options;
  return show(label);
}

class Cache {
  label: Label | null | undefined;
  readonly all: (Label | undefined)[] = [];
  readonly named: Record<string, Label> = {};
  constructor(label?: Label) {
    this.label = label;
  }

  fill(count: number): string {
    this.label ??= `filled ${count}`;
    this.all[count] ??= box(count);
    this.named[`name ${count % 2}`] ??= count % 3 ? 'text' : box(count);
    return `${show(this.label)} ${show(this.all[count])} ${Object.values(this.named).map(show).join('/')}`;
  }

  shrink(): string {
    this.label &&= typeof this.label === 'string' ? '' : this.label.tag;
    const before = show(this.label);
    this.label ||= box(5);
    return `${before} ${show(this.label)}`;
  }
}

function variables(count: number): string {
  let label: Label | undefined = count % 2 ? undefined : box(count);
  const got = (label ??= `made ${count}`);
  const same = got === label;
  let other: Label | number = count % 3;
  const second = (other ||= box(count));
  let third: Label | null = count % 2 ? 'text' : null;
  const last = (third &&= box(count));
  return `${show(got)} ${same} ${show(second)} ${second === other} ${show(last)} ${show(third)}`;
}

// The right side is evaluated only if it is needed.
function lazy(): string {
  const before = made;
  let label: Label | undefined = 'here';
  label ??= box(1);
  let empty: Label = '';
  empty &&= box(2);
  return `${show(label)} ${show(empty)} ${made - before}`;
}

export function main() {
  const lines: unknown[] = [];
  lines.push(text({ count: 1 }), text({ label: 'a', count: 2 }), text({ label: box(3), count: 3 }));
  lines.push(object({ count: 1 }), object({ label: 'label', count: 2 }));
  lines.push(pair(1), pair(2));
  lines.push(nulls({}), nulls({ label: null }), nulls({ label: 'a' }), nulls({ label: box(1) }));
  for (const cache of [new Cache(), new Cache('text'), new Cache(box(9))]) {
    for (let count = 0; count < 4; count++) lines.push(cache.fill(count));
    lines.push(cache.fill(1), cache.shrink(), cache.shrink());
  }
  for (let count = 0; count < 6; count++) lines.push(variables(count));
  lines.push(lazy());
  return lines;
}
