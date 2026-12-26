// Strings that grow where they are kept, share memory with what they are made of, or are never
// made at all.

class Out {
  text = '';
  title = 'start';
  write(piece: string): void {
    this.text += piece;
  }
  both(piece: string): void {
    this.text = this.text + piece + '|' + this.text.length;
    this.title = piece + this.title;
  }
}

let shared = '';
function emit(piece: string): string {
  shared += piece;
  return shared;
}

const NAMES = ['one', 'two', 'thr\u00e9e', 'f\u043eur', '', '\ud83d', '\ude00', 'a longer name than the others'];

function check(text: string): string {
  let hash = 0;
  for (let index = 0; index < text.length; index++) hash = (hash * 31 + text.charCodeAt(index)) | 0;
  return `${text.length}:${hash}`;
}

function fields(times: number): string {
  const out = new Out();
  const other = out;
  const seen: string[] = [];
  for (let index = 0; index < times; index++) {
    out.write(NAMES[index % NAMES.length]);
    // The text from before stays as it is.
    if (index % 7 === 0) seen.push(other.text);
    other.text += index;
    if (index % 50 === 0) out.both('<' + index);
  }
  return [check(out.text), check(out.title), check(seen.join()), seen[2]].join(' ');
}

/** What is added changes the text itself, but the text from before is what it is added to. */
function changing(): string {
  const out = new Out();
  const change = (piece: string): string => {
    out.text = 'changed ' + piece;
    return piece;
  };
  out.text = 'before ';
  out.text += change('x');
  const first = out.text;
  out.text += out.text + change('y') + out.text;
  shared = 'before ';
  shared += emit('z');
  let local = 'a';
  const add = (): string => (local += 'b');
  local += add() + add();
  let text = 'c';
  text += text;
  text += text + text;
  return [first, out.text, shared, local, text].join('/');
}

function failing(): string {
  const out = new Out();
  out.text = 'kept';
  shared = 'kept';
  const fail = (): string => {
    throw new Error('no');
  };
  let caught = '';
  try {
    out.text += 'a' + fail();
  } catch (error) {
    caught += (error as Error).message;
  }
  try {
    shared += fail();
  } catch (error) {
    caught += (error as Error).message;
  }
  const long = 'x'.repeat(2 ** 28);
  try {
    out.text += long + long;
  } catch (error) {
    caught += (error as Error).name;
  }
  try {
    shared += long + long;
  } catch (error) {
    caught += (error as Error).name;
  }
  try {
    caught += (long + long + caught).length;
  } catch (error) {
    caught += (error as Error).name;
  }
  try {
    caught += long + long + caught === shared;
  } catch (error) {
    caught += (error as Error).name;
  }
  return [out.text, shared, caught].join('/');
}

function separated(names: string[]): string {
  let text = '';
  for (const name of names) text = text ? text + ', ' + name : name;
  let last: string | undefined;
  for (const name of names) last = last === undefined ? name : `${last};${name}`;
  let missing = names[names.length];
  missing += '!';
  return text + ' ' + last + ' ' + missing;
}

function unmade(names: string[]): string {
  let total = 0;
  let same = 0;
  const calls: string[] = [];
  const named = {
    toString(): string {
      calls.push('named');
      return 'on';
    },
  };
  for (const name of names) {
    total += (name + '-' + total).length + `${name}${named}`.length;
    if (name + '' === 'one') same++;
    if ('t' + 'w' + names[1][2] === name) same += 10;
    if (name !== `${named}e`) same += 100;
    if (names[names.length] === 'undefined' + names[4]) same += 1000;
    if (name[0] + 'n' + 'e' === names[0]) same += 10000;
  }
  return `${total} ${same} ${calls.length}`;
}

function ends(times: number): string {
  let text = '';
  const all: string[] = [];
  for (let index = 0; index < times; index++) {
    text = NAMES[index % NAMES.length] + text;
    text = '(' + text + ')' + index;
    if (index % 97 === 0) all.push(text, text.slice(3, -5) + '.', text.slice(-200) + text);
  }
  return check(text) + ' ' + all.map(check).join();
}

/** Strings that grow at the start, at both ends, or as they are returned. */
function around(times: number): string {
  const kept: string[] = [];
  let front = '';
  let both = 'middle';
  let mixed = 'x'.repeat(520);
  let missing: string | undefined;
  for (let index = 0; index < times; index++) {
    const name = NAMES[index % (index < 200 ? 3 : NAMES.length)];
    front = name + index + front;
    both = `<${name}>${both}</${name}>`;
    if (index % 3 === 0) mixed = index + mixed;
    else mixed += name;
    missing = '(' + missing;
    if (index % 41 === 0) kept.push(front, both, mixed, both);
    if (index % 100 === 0) front = front + front;
    if (index % 90 === 0) both = both + 'and ' + both;
  }
  return [front, both, mixed, missing ?? '', ...kept].map(check).join();
}

function ended(text: string, name: string): string {
  let out = text;
  for (const c of name) out += c;
  const before = out;
  if (name.length > 4) return out + before + name;
  return name === '' ? out + '.' : before.length > 9 ? out + name + out : `${out}${name}!`;
}

function guarded(text: string): string {
  let out = text + '1';
  try {
    if (text === 'a') return out + '2';
    return out + NAMES[9].length;
  } catch {
    return out + '3';
  } finally {
    out += '4';
    shared = out;
  }
}

/** Several variables that the same functions change. */
function together(names: string[]): string {
  let head = '';
  let body = 'b';
  let count = 0;
  let last = names[0];
  let [one, two, three, four, five] = ['1', '2', '3', '4', '5'];
  const functions = [
    (name: string): void => {
      one += name;
      two = two + one.length + name;
      three = name + three;
      four += `${one}${five}`;
      five = '5' + name;
    },
    (name: string): void => {
      head += name;
      count++;
    },
    (name: string): void => {
      body += head + name + count;
      last = name;
    },
    (name: string): void => {
      body = name + body;
      for (let index = 0; index < head.length; index++) count += head.charCodeAt(index) & 1;
    },
  ];
  for (const name of names) for (const it of functions) it(name);
  return [head, body, count, last, one, two, three, four, five].join('/');
}

/** Several strings are made by adding to the same one. */
function branches(): string {
  let base = '0123456789'.repeat(40);
  const all: string[] = [];
  for (let index = 0; index < 40; index++) {
    const one = base + index;
    const two = base + '\u2013' + index;
    const three = base + one;
    base = index % 3 === 0 ? one : index % 3 === 1 ? base + 'x' : two;
    all.push(one, two, three.slice(-450), base);
  }
  return all.map(check).join() + (all[0] < all[1]) + (all[4] === all[8]);
}

function deep(times: number): string {
  let left = 'x'.repeat(300);
  let right = 'y'.repeat(300);
  const object: { text: string } = { text: '' };
  for (let index = 0; index < times; index++) {
    left = left + 'a';
    right = 'b' + right;
    object['text'] += 'c';
  }
  // One is freed without ever being read.
  const unread = right + 'z' + left;
  return [check(left), check(right), check(object.text), unread.length].join(' ');
}

interface Item {
  name: string;
  children: Item[];
}
const tree = (depth: number): Item => ({
  name: `item${depth}`,
  children: depth === 0 ? [] : [tree(depth - 1), tree(depth - 1), tree(depth - 1)],
});
function render({ name, children }: Item): string {
  let inside = '';
  for (const child of children) inside += render(child);
  return `<${name} title="${name.length}">${inside}</${name}>`;
}

function numbers(): string {
  let text = '';
  for (const value of [0, -0, 1.5, NaN, 1e21, -7]) text += value + ' ';
  text += true;
  text += null;
  text += undefined;
  text += 12n;
  return text;
}

// Each call of the closure needs the variable of the function around it.
function prefixed(names: string[], count: number): string {
  const prefix = `${count}:`;
  const doubled = names.map((name) => {
    const twice = name + name;
    return twice + prefix;
  });
  return names.map((name) => `${prefix}  ${name}`).join() + doubled.join();
}

export function main(): string {
  return [
    fields(400),
    changing(),
    failing(),
    separated(NAMES),
    unmade(NAMES),
    ends(600),
    branches(),
    around(700),
    check(together(NAMES)),
    NAMES.map((name) => ended('to ', name) + ended(name, 'a')).join('|'),
    guarded('a') + shared + guarded('b') + shared,
    deep(50_000),
    check(render(tree(6))),
    numbers(),
    prefixed(NAMES, NAMES.length),
    NAMES.reduce((text, name) => text + name + '.', ''),
  ].join('\n');
}
