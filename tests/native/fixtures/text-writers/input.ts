// Functions that return a text add it to the text of what calls them.
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const ATTRIBUTE = /[&"<]/g;
const CONTENT = /[&<]/g;

function escape(value: string, isAttribute = false): string {
  const pattern = isAttribute ? ATTRIBUTE : CONTENT;
  pattern.lastIndex = 0;
  let escaped = '';
  let last = 0;
  while (pattern.test(value)) {
    const index = pattern.lastIndex - 1;
    const unit = value[index];
    escaped += value.substring(last, index) + (unit === '&' ? '&amp;' : unit === '"' ? '&quot;' : '&lt;');
    last = index + 1;
  }
  return escaped + value.substring(last);
}

function attribute(name: string, value: string | null): string {
  if (value === null) return '';
  return ` ${name}${value === '' ? '' : `="${escape(value, true)}"`}`;
}

function write(value: Json): string {
  if (value === null) return 'null';
  if (typeof value === 'string') return `"${escape(value)}"`;
  if (Array.isArray(value)) {
    let result = '[';
    for (let index = 0; index < value.length; index++) {
      if (index > 0) result += ',';
      if (value[index] === false) return `none of ${value.length}`;
      result += write(value[index]);
    }
    return result + ']';
  }
  if (typeof value === 'object') {
    return `{${Object.keys(value).map((key) => `${key}:${write(value[key])}`).join(',')}}`;
  }
  return `${value}`;
}

// What is written before it throws can't stay in a text that goes on.
function strict(value: string): string {
  if (value === 'bad') throw new Error(`no ${value}`);
  return `<${value}>`;
}

function pair(left: string, right: string): string {
  return strict(left) + strict(right);
}

function collect(values: string[][]): string {
  let all = 'all:';
  for (const [left, right] of values) {
    try {
      all += '(' + pair(left, right) + ')';
    } catch (error) {
      all += `[${(error as Error).message}]`;
    }
  }
  return all;
}

// The order in which parts run.
const order: string[] = [];
function noted(name: string): string {
  order.push(name);
  return `${name}${order.length}`;
}
class Shown {
  constructor(private name: string) {}
  toString() {
    order.push(`text of ${this.name}`);
    return this.name;
  }
}

function chosen(count: number): string {
  for (let round = 0; ; round++) {
    if (round === count) return `none after ${round}`;
    let text = 'round ';
    text += round;
    if (round === 3) return `${text}, ${count}`;
    if (round === 4) return text;
  }
}

function inFinally(value: string): string {
  try {
    return `try ${strict(value)}`;
  } finally {
    order.push('finally');
  }
}

function firstOf(values: Iterable<string>): string {
  for (const value of values) {
    let text = 'first ';
    text += value;
    if (value !== '') return text + '!';
  }
  return `no first`;
}

function changed(text: string): string {
  let result = 'a';
  result += text;
  const before = result.length;
  result += strict(text);
  return `${result}/${before}`;
}

function wide(text: string): string {
  let result = 'ab';
  result += text;
  if (text.length > 2) return `cut ${text.length}`;
  return result + 'é';
}

const again = (depth: number): string => (depth === 0 ? '.' : `(${again(depth - 1)}${again(depth - 1)})`);

function* names(): Generator<string> {
  yield '';
  yield 'name';
}

let shared = 'shared';
function changesShared(): string {
  shared += '+';
  return `<${shared}>`;
}

// Its object has functions of its own.
function counted(text: string): string {
  const counter = {
    count: 0,
    up() {
      this.count += text.length;
      return this.count;
    },
  };
  const twice = () => counter.up() + counter.up();
  return `${text}: ${twice()}, ${counter.up()}`;
}

export function main(): void {
  const row = { name: 'a & b < "c"', tags: ['x', 'y&z'], none: null, list: [1, 2.5, [true]], deep: [[false, 1], { a: [] }] };
  console.log(write(row));
  console.log(`<a${attribute('href', '/a?b&c="d"')}${attribute('hidden', '')}${attribute('no', null)}>${escape(row.name)}</a>`);
  console.log(collect([['a', 'b'], ['a', 'bad'], ['bad', 'b'], ['c', 'd']]));
  console.log(`${noted('one')} ${new Shown('two')} ${noted('three')}` + noted('four'), order.join());
  console.log([0, 2, 5].map(chosen).join('; '), chosen(9), `<${chosen(1)}|${chosen(9)}>`);
  try {
    console.log(`${inFinally('good')} ${inFinally('bad')}`);
  } catch (error) {
    console.log(String(error), order.slice(-2).join());
  }
  console.log(`${firstOf(names())} ${firstOf(new Set(['']))} ${firstOf(['é', 'b'])}`);
  console.log(`${changed('t')} ${wide('ж')} ${wide('жжж')} ${wide('c')}`, `${wide('ж')}`.length);
  console.log(`${again(3)}`, again(2).length);
  console.log(`${shared} ${changesShared()} ${shared} ${changesShared()}` + shared + changesShared());
  let own = 'own';
  own += changesShared();
  const kept = own;
  own += changesShared();
  own += own + changesShared();
  console.log(kept, own, own === kept);
  console.log(`${counted('one')} ${counted('three')}`);
  let empty = '';
  empty += wide('жжж');
  console.log(empty, empty.length, `${strict('')}${''}`);
  const long = Array.from({ length: 700 }, (_, index) => ({ id: index, text: '<é>'.repeat(index % 4) }));
  const text = `${write(long)}`;
  console.log(text.length, text.slice(0, 80), text.slice(-40));
}
main();
