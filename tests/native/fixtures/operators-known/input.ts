// Operators, and reads and writes of elements, of any value next to one whose type is known.

const attempt = (run: () => unknown): string => {
  try {
    const result = run();
    if (typeof result === 'bigint') return `${result}n`;
    if (typeof result === 'string') return JSON.stringify(result);
    return Object.is(result, -0) ? '-0' : String(result);
  } catch (error) {
    return String(error);
  }
};

const values: any[] = [
  undefined, null, true, false, 0, -0, 1, 1.5, NaN, Infinity, '', '1', ' 1 ', 'true', 'b', 'ü', '✓', 0n, 1n,
  2n ** 70n, Symbol('s'), {}, [], [1], ['b'], { valueOf: () => 1 }, { toString: () => 'b' },
  { valueOf() { throw new TypeError('no value'); } },
];

function withNumber(value: any, number: number): string[] {
  return [
    attempt(() => value === number), attempt(() => number !== value), attempt(() => value == number),
    attempt(() => number != value), attempt(() => value < number), attempt(() => number < value),
    attempt(() => value > number), attempt(() => value <= number), attempt(() => number >= value),
    attempt(() => value + number), attempt(() => number + value), attempt(() => value - number),
  ];
}

function withString(value: any, text: string): string[] {
  return [
    attempt(() => value === text), attempt(() => text !== value), attempt(() => value == text),
    attempt(() => text != value), attempt(() => value < text), attempt(() => text < value),
    attempt(() => value > text), attempt(() => value <= text), attempt(() => text >= value),
    attempt(() => value + text), attempt(() => text + value),
  ];
}

function withBoolean(value: any, flag: boolean): string[] {
  return [
    attempt(() => value === flag), attempt(() => flag !== value), attempt(() => value == flag),
    attempt(() => flag != value), attempt(() => value < flag), attempt(() => flag >= value),
    attempt(() => value + flag), attempt(() => flag + value),
  ];
}

const numbers: number[] = [0, 1, -1, 1.5, 4294967295, 4294967296, NaN, -0];
const names: string[] = ['0', '1', '-1', 'length', 'b', '01', '4294967295', 'missing', '__proto__'];

function make(): any[] {
  return ['text', '✓ü', [1, , 'c'], { 0: 'zero', b: 'named', '-1': 'minus', 4294967296: 'large' }, new Uint8Array([7, 8]),
    5, true, 10n, undefined, null, Object.freeze(['frozen']), Object.freeze({ b: 1 })];
}

const shown = (value: any): string => (typeof value === 'function' || typeof value === 'object' && value !== null
  ? Object.prototype.toString.call(value) : attempt(() => value));

function elements(): void {
  make().forEach((value, at) => {
    for (const index of numbers) {
      console.log('number', at, index, attempt(() => shown(value[index])), attempt(() => index in value),
        attempt(() => Object.hasOwn(value, index)), attempt(() => Object.prototype.hasOwnProperty.call(value, index)));
    }
    for (const name of names) {
      console.log('name', at, name, attempt(() => shown(value[name])), attempt(() => name in value),
        attempt(() => Object.hasOwn(value, name)), attempt(() => Object.prototype.hasOwnProperty.call(value, name)));
    }
    const flag: boolean = at > 3;
    console.log('flag', attempt(() => shown(value[flag as any])));
  });
}

/** The same, but only the name of an error. */
const changed = (run: () => unknown): string => {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).name;
  }
};

function writes(): void {
  for (const index of numbers) {
    make().forEach((value, at) => {
      if (index > 4294967295 && Array.isArray(value)) return;
      console.log('write', at, index, changed(() => { value[index] = 'new'; return value[index]; }),
        changed(() => { value[index] = index; return value[index]; }), changed(() => delete value[index]));
    });
  }
  for (const name of ['0', 'b', 'other']) {
    make().forEach((value, at) => {
      console.log('write', at, name, changed(() => { value[name] = 'new'; return value[name]; }),
        changed(() => delete value[name]));
    });
  }
}

/** What an operand is when it is evaluated, even if the other one changes it. */
function order(any: any): void {
  let i = 1;
  let text = 'a';
  const list: any = [0, 1, 2, 3, 4, 5, 6, 7];
  console.log(i === (i++, any), i, i < (i = 9, any), i, any === (i = 1), i + (i = 5, any));
  console.log(text === (text = 'b', any), text, any < (text = 'c'), text in { [(text = 'd')]: 1 }, text);
  i = 1;
  list[i] = i = 3;
  list[i] = list[i++] + list[i];
  console.log(list.join(), i);
}

const greeting: any = { hello(name: string): string { return `hello ${name}`; }, 3: () => 'three' };
function methods(name: string, index: number): void {
  console.log(greeting[name]('you'), greeting[index](), changed(() => greeting[name + '!']('you')));
}

/** An array that holds itself where something else was. */
function cycles(count: number): number {
  let length = 0;
  for (let i = 0; i < count; i++) {
    const list: any = [0, { list: null }];
    list[i % 2] = list;
    length += list[i % 2].length;
  }
  return length;
}

export function main(): void {
  for (const value of values) {
    for (const number of [0, 1, -0, NaN]) console.log(withNumber(value, number).join(' | '));
    for (const text of ['', '1', 'b', 'true', '✓']) console.log(withString(value, text).join(' | '));
    for (const flag of [true, false]) console.log(withBoolean(value, flag).join(' | '));
  }
  elements();
  writes();
  order(1);
  order('b');
  methods('hello', 3);
  console.log(cycles(1000));
}
