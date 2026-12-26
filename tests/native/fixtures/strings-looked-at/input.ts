// Strings that are only made to look at, which are on the stack, and those among them that something
// keeps after all.

const SENTENCE = ['It was the best of times', 'it was the worst of times', ''].join(', ');
const LONG = SENTENCE.repeat(20);
const MIXED = ['plain text Ж', '中文 and é again '].join(' ');

function kept(text: string, from: number, to: number, all: string[], seen: Set<string>): string {
  const part = text.slice(from, to);
  if (seen.has(part)) return 'seen ' + part.length;
  if (part.length > 3) {
    seen.add(part);
  }
  return `${part}|${part.length}|${all.length}`;
}

function counted(words: string[]): string {
  const counts = new Map<string, number>();
  const named: Record<string, number> = {};
  for (const word of words) {
    const stem = word.substring(0, 3);
    const known = counts.get(stem);
    if (known === undefined) counts.set(stem, 1);
    else counts.set(stem, known + 1);
    named[stem] = (named[stem] ?? 0) + 1;
  }
  const names = Object.keys(named).join();
  return `${[...counts].map(([stem, count]) => `${stem}=${count}`).join()} ${names}`;
}

function isDigits(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 48 || code > 57) return false;
  }
  return text.length > 0;
}

function classify(text: string, index: number): string {
  const word = text.slice(index, index + 4).trim();
  switch (word) {
    case 'the':
      return 'article';
    case 'was':
      return 'verb';
    default:
      return isDigits(word) ? 'number' : word.length < 3 ? 'short' : 'other';
  }
}

function numbers(): string {
  const found: string[] = [];
  let digits = 0;
  for (const value of [0, 7, -7, 1.5, 1e21, 1e-7, 123456789012, Number.NaN, -0, 2 ** 53, -1 / 3]) {
    const text = String(value);
    const other = value.toString();
    digits += text.length + other.length;
    if (text !== other || text < '0') found.push(text);
  }
  return `${digits} ${found.join()}`;
}

/** The variable that the part is of changes while the part is used. */
function changed(start: string): string {
  let rest = start;
  let out = '';
  while (rest.length > 0) {
    const head = rest.slice(0, 5);
    rest = rest.slice(5);
    out += head.length;
    if (head.includes('t')) out += head.toUpperCase();
  }
  return out;
}

/** Longer than there is room for, and parts of strings that aren't there for long. */
function made(count: number): string {
  let total = 0;
  const last: string[] = [];
  for (let i = 0; i < count; i++) {
    const key = `${i}:${SENTENCE.slice(i, i + 20)}:${i % 3 === 0 ? SENTENCE : ''}`;
    total += key.length + key.charCodeAt(key.length - 1);
    const middle = key.slice(1, 40);
    const inner = middle.trim();
    if (inner.endsWith('t')) last.push(inner);
    total += middle.length - inner.length;
  }
  return `${total} ${last.join('/')}`;
}

/** A long part shares memory with the string it is of, also if something keeps it. */
function shared(): string {
  let keep = '';
  const part = LONG.slice(10, 900);
  const inside = part.slice(5, 700);
  if (inside.length > 600) keep = inside;
  const again = inside.slice(1, 300);
  return `${keep.length} ${keep.indexOf('worst')} ${again.lastIndexOf('best')} ${part.length}`;
}

function wide(): string {
  const found: string[] = [];
  for (let i = 0; i < MIXED.length; i += 5) {
    const part = MIXED.slice(i, i + 5);
    const more = `${part}${i}`;
    if (more.length % 2 === 0) found.push(more);
    if (part === 'plain' || part === 'é aga' || part > 'я') found.push(part.toUpperCase());
  }
  const lone = '😀'.slice(0, 1);
  if (lone.length === 1) found.push(lone.charCodeAt(0).toString(16));
  return found.join('_');
}

function properties(object: Record<string, unknown>, names: string): string {
  let out = '';
  for (let i = 0; i < 40; i++) {
    const name = names.slice(i % 4, (i % 4) + 1 + (i % 2));
    const value = (object as any)[name];
    if (value !== undefined) out += String(value);
  }
  return out;
}

function* parts(text: string): Generator<number> {
  for (let i = 0; i < 12; i += 4) {
    const part = text.slice(i, i + 4);
    yield part.length;
    yield part.charCodeAt(0);
  }
}

async function later(text: string): Promise<string> {
  const part = text.slice(3, 60);
  await null;
  const short = part.trim();
  await null;
  return `${short.length}${part.startsWith('was')}`;
}

export async function main(): Promise<void> {
  const seen = new Set<string>();
  const all: string[] = [];
  for (let i = 0; i < 12; i++) all.push(kept(SENTENCE, (i * 4) % 20, (i * 4) % 20 + (i % 7), all, seen));
  console.log(all.join('\n'));
  console.log([...seen].join('+'));
  console.log(counted(LONG.split(' ')));
  console.log([0, 3, 7, 11, 24, 29].map((index) => classify(SENTENCE, index)).join());
  console.log(classify(' 123 45', 0), classify(' 123 45', 5));
  console.log(numbers());
  console.log(changed(SENTENCE));
  console.log(made(30));
  console.log(shared());
  console.log(wide());
  console.log(properties({ a: 1, ab: 2, b: 3, bc: 4, c: 5, d: 6 }, 'abcd'));
  console.log([...parts(SENTENCE)].join());
  console.log(await later(SENTENCE));
  console.log(SENTENCE.slice(3, 6) === LONG.slice(3, 6), SENTENCE.trim().slice(-6).trimEnd().length);
  console.log(LONG.slice(0, 100).split(' ').length, Number(' 12 '.trim()), parseInt('x42'.slice(1), 10));
  console.log(seen.has(SENTENCE.slice(4, 9)), all.includes(`${1}|`), all.indexOf(String(3)));
}
