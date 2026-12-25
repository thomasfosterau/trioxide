// Variables with declared types that get values from code without types.

const parse = (text: string): any => JSON.parse(text);

interface Order {
  id: number;
  name: string;
  paid: boolean;
  note?: string;
}

function total({ id, name, paid, note = 'none' }: Order, scale: number = 2): string {
  const next = { id, name, scale };
  id += 1;
  return `${id * scale} ${name.toUpperCase()} ${paid ? 'paid' : 'open'} ${note} ${JSON.stringify(next)}`;
}

function checked(value: number, text: string, flag: boolean): string {
  // These look at values that their types don't have.
  const parts = [value === null ? 'null' : value, text ?? 'nothing', typeof flag];
  return parts.join(' ');
}

function converted(value: number): number {
  return Number(value) + 1;
}

function isLong(text: string): text is 'long' {
  return text.length > 3;
}

class Point {
  constructor(
    readonly x: number,
    private y: number,
  ) {}
  sum(z: number): number {
    return this.x + this.y + z;
  }
}

function assigned(input: any): string {
  let count: number = input.count;
  let word: string;
  let done: boolean | undefined;
  ({ word, done } = input);
  count++;
  for (const { size, label } of input.items as { size: number; label: string }[]) {
    count += size;
    word += label;
  }
  const show = (count: number) => `${count}/${word}`;
  return `${count} ${word} ${done} ${show(count * 2)}`;
}

// An index that is too large gives `undefined`, whatever the type says.
function past(list: number[], names: string[]): string {
  const describe = (value: number, name: string) => `${value === undefined} ${value + 1} ${name}`;
  return `${describe(list[1], names[1])} ${describe(list[5], names[5])}`;
}

function callbacks(input: any): string {
  const twice = (value: number) => value * 2;
  const log: string[] = [];
  input.numbers.forEach((value: number, index: number) => log.push(`${index}:${twice(value)}`));
  input.names.map((name: string) => log.push(name.slice(1)));
  setTimeout((text: string) => console.log('later', text.length), 0, input.names[0]);
  return log.join(' ');
}

function shadowed(value: string): string {
  const inner = (value: number) => {
    {
      const value = parse('true') as boolean;
      if (value) return `inner ${value}`;
    }
    return value;
  };
  return `${inner(parse('1'))} ${value.length}`;
}

async function later(id: number, name: string): Promise<string> {
  const more: number = await Promise.resolve(parse('5'));
  return `${id + more} ${name}`;
}

function* counting(from: number, to: number): Generator<number> {
  for (let value: number = from; value < to; value++) yield value;
}

// Tests for a falsy value find `null` too.
function tested(text: string, count: number): string {
  if (!text) return `none ${count || 'zero'}`;
  return text;
}

// The type checker takes timers for numbers, as they are in browsers.
function timers(): void {
  let timer: number;
  timer = setTimeout(() => console.log('never'), 1);
  const id = globalThis.setInterval(() => clearInterval(id), 1);
  const stop = (timer: number) => clearTimeout(timer);
  stop(timer);
  console.log(id === undefined);
}

function missing(value: number): string {
  try {
    return (value as any).toFixed(1);
  } catch (error) {
    // What was caught may be anything.
    const { message, code } = error as { message: string; code: number };
    const name: string = (error as { name: any })?.name;
    return `${name} ${message} ${code}`;
  }
}

// Operators with one operand of a known type.
function mixed(value: number, text: string, input: any): string {
  const half = () => input.half as any;
  return [half() * value, half() - input.half, half() < value, value > half(), half() + value, text + value, half() * +text].join();
}

function thrown(): string {
  try {
    throw Object.assign(new Error('no'), { code: 'EXIST' });
  } catch (error) {
    const { code } = error as { code: number };
    return `${code}`;
  }
}

export async function main(): Promise<void> {
  const order = parse('{ "id": 7, "name": "tea", "paid": true }');
  console.log(total(order), total({ ...order, note: 'soon', paid: false }, parse('1.5')));
  console.log(checked(parse('null'), parse('null'), parse('"yes"')), converted(parse('"41"')));
  console.log(isLong(parse('"text"')), new Point(parse('1'), parse('2')).sum(parse('3')));
  const items = [{ size: 2, label: 'b' }];
  console.log(assigned({ count: 1, word: 'a', items }), assigned({ count: 1, word: 'a', done: true, items }));
  console.log(past([1, 2], ['a', 'b']));
  console.log(callbacks(parse('{ "numbers": [1, 2.5], "names": ["ab", "cd"] }')));
  console.log(shadowed(parse('"word"')), await later(parse('1'), parse('"x"')));
  timers();
  console.log(tested(parse('null'), parse('null')), tested(parse('"a"'), 1));
  console.log([...counting(parse('1'), parse('4'))], missing([1][3]), thrown());
  console.log(mixed(parse('3'), parse('"4"'), parse('{ "half": 0.5 }')), mixed([1][2], 'x', { half: '2' }));
}
