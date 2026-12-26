// Unions of objects that only their properties tell apart, which `in` looks for.

type Result = { value: number } | { error: string; code: number };

function parse(text: string): Result {
  const number = Number(text);
  return Number.isNaN(number) ? { error: `not a number: ${text}`, code: text.length } : { value: number };
}

function read(result: Result): string {
  if ('error' in result) return `${result.error} (${result.code})`;
  return `value ${result.value}`;
}

type Shape =
  | { radius: number; name: string }
  | { width: number; height: number; name: string }
  | { points: [number, number][]; name: string };

function area(shape: Shape): number {
  if ('radius' in shape) return Math.round(Math.PI * shape.radius ** 2);
  if ('width' in shape) return shape.width * shape.height;
  let sum = 0;
  for (const [x, y] of shape.points) sum += x * y;
  return sum;
}

type Node = string | { children: Node[] } | { reference: string };

function render(node: Node): string {
  if (typeof node === 'string') return node;
  if ('children' in node) return `(${node.children.map(render).join(' ')})`;
  return `#${node.reference}`;
}

// The property is there although it holds `undefined`.
type Setting = { name: string; value: string | undefined } | { name: string };

function describe(setting: Setting): string {
  return 'value' in setting ? `${setting.name}=${setting.value}` : `${setting.name} isn't set`;
}

// All have one of these, and none the other.
function always(count: number): string {
  const pair = { first: count, second: count + 1 };
  return `${'first' in pair} ${'third' in pair} ${'toString' in pair}`;
}

// The property comes later.
interface Counter {
  count: number;
  last?: string;
}

function counters(words: string[]): string {
  const all: Counter[] = words.map(() => ({ count: 0 }));
  words.forEach((word, index) => {
    if (word.length > 2) all[index]!.last = word;
    all[index]!.count += word.length;
  });
  return all.map((it) => ('last' in it ? `${it.last}:${it.count}` : `${it.count}`)).join(' ');
}

// One is a copy with more properties.
type Item = { id: number } | { id: number; label: string };

function label(items: Item[]): string {
  const all = items.map((it): Item => (it.id % 2 ? { ...it, label: `odd ${it.id}` } : it));
  return all.map((it) => ('label' in it ? it.label : String(it.id))).join(', ');
}

// `undefined` can't be searched.
function missing(results: Result[], index: number): string {
  try {
    return String('error' in (results[index] as Result));
  } catch (error) {
    return error instanceof TypeError ? 'TypeError' : 'another error';
  }
}

type Message = { text: string } | { binary: number[] };

function written(count: number): string {
  const all: Message[] = [];
  for (let index = 0; index < count; index++) {
    all.push(index % 2 ? { binary: [index, index * 2] } : { text: `message ${index}` });
  }
  const texts = all.filter((it) => 'text' in it).length;
  return `${texts} ${JSON.stringify(all)}`;
}

export function main() {
  const lines: unknown[] = [];
  const results = ['1', 'two', '3.5', 'four'].map(parse);
  lines.push(results.map(read).join('; '));
  const shapes: Shape[] = [];
  for (let index = 1; index < 5; index++) {
    shapes.push({ radius: index, name: `circle ${index}` });
    shapes.push({ width: index, height: index + 1, name: `rectangle ${index}` });
    shapes.push({ points: [[index, 1], [2, index]], name: `polygon ${index}` });
  }
  lines.push(shapes.map((it) => `${it.name} ${area(it)}`).join('; '));
  lines.push(render({ children: ['a', { reference: 'b' }, { children: ['c', { children: [] }] }] }));
  const settings: Setting[] = [{ name: 'a', value: 'x' }, { name: 'b' }, { name: 'c', value: undefined }];
  lines.push(settings.map(describe).join('; '));
  lines.push(always(results.length));
  lines.push(counters(['a', 'word', 'to', 'count']));
  lines.push(label([{ id: 1 }, { id: 2 }, { id: 3, label: 'three' }, { id: 4, label: 'four' }]));
  lines.push(missing(results, 1), missing(results, 0), missing(results, 9));
  lines.push(written(4));
  return lines;
}
