// Strings that the compiler keeps in a type of their own.

const log = (...values: unknown[]): void => console.log(...values);

function positions(text: string): void {
  log(text.length, text.charCodeAt(0), text.charCodeAt(1.9), text.charCodeAt(-1), text.charCodeAt(NaN));
  log(text.charAt(1), text.charAt(99) === '', text.charAt(-0.5), text.codePointAt(2), text.codePointAt(99), text.codePointAt(-0.5), text.codePointAt(1.5), text.charAt(1.5));
  log(text[0], text[99], text[-1], text[0.5], text[text.length - 1]);
  log(text.slice(1), text.slice(-3, -1), text.slice(2, 1) === '', text.slice(NaN, Infinity), text.slice());
  log(text.substring(3, 1), text.substring(-5, 2), text.substring(2), text.substring(NaN));
  log(text.indexOf('l'), text.indexOf('l', 3), text.indexOf(''), text.indexOf('', 99), text.indexOf('zz'));
  log(text.lastIndexOf('l'), text.lastIndexOf('l', 2), text.lastIndexOf('l', NaN), text.lastIndexOf('h', -4));
  log(text.startsWith('he'), text.startsWith('l', 2), text.endsWith('o'), text.endsWith('l', 4), text.includes('ell', 2));
  log(text.padStart(8), text.padStart(8, 'ab') + '|', text.padEnd(9, 'xyz'), text.padEnd(2), text.padEnd(9, ''));
  log(text.toUpperCase(), text.repeat(2), text.repeat(0) === '', ('  ' + text + '\n').trim(), (' ' + text + ' ').trimStart() + '|');
  log(text.replace('l', '[$&]'), text.replaceAll('l', "$`-$'"), text.replaceAll('', '.'), text.replace('q', 'z'));
}

function wide(text: string): void {
  log(text.length, text.charCodeAt(1), text.codePointAt(1), JSON.stringify(text[1]), text.slice(3));
  log(text.toLowerCase(), text.toUpperCase(), text + 'é' + 1 + true, JSON.stringify(text.charAt(2) + 'x'));
  log(text === 'Ä😀ß', text < 'Z', text > 'Z', text !== 'Ä' + '😀' + 'ß');
}

/** Adds to a string in a loop, past what is copied. */
function added(count: number): string {
  let all = '';
  for (let i = 0; i < count; i++) {
    all += i + ',';
    all = all + `${i % 2 === 0}` + ';';
  }
  return all;
}

/** What is on the left is read before the right assigns it. */
function ordered(): string {
  let text = 'a';
  const first = text + (text = 'b') + text;
  let other = 'x';
  const second = `${other}${(other = 'y')}${other}`;
  let last = 'l';
  const third = last + '-' + (last += 'm') + last.concat(last);
  return first + second + third;
}

const calls: string[] = [];
const noisy = (name: string) => ({
  toString() { calls.push(name + ' text'); return name; },
  valueOf() { calls.push(name + ' value'); return name + '!'; },
});
function called(name: string): string { calls.push(name); return name; }

/** Both operands are evaluated before the left one is converted. */
function conversions(): void {
  log((noisy('a') as unknown as string) + called('b') + noisy('c'));
  log(`${noisy('d')}${called('e')}${noisy('f')}`);
  log('n: ' + null + undefined + 1.5 + -0 + 1e21 + [1, 2] + 10n);
  log(calls.join());
  try {
    log('s' + (Symbol('t') as unknown as string));
  } catch (error) {
    log(String(error));
  }
  for (const count of [-1, Infinity]) {
    try {
      log('ab'.repeat(count));
    } catch (error) {
      log(String(error));
    }
  }
}

function compared(a: string, b: string): string {
  if (a === b) return 'same';
  if (a < b) return a <= b ? 'less' : 'never';
  return a >= b && a > b ? 'more' : 'never';
}

function chosen(text: string): number {
  switch (text) {
    case 'one': return 1;
    case 'tw' + 'o': return 2;
    default: return text ? 3 : 0;
  }
}

class Named {
  name = 'none';
  prefix: string;
  constructor(prefix: string) { this.prefix = prefix; }
  rename(name: string): string {
    const old = this.name;
    this.name = this.prefix + name;
    this.name += '!';
    return old;
  }
}

/** A closure shares this one, and a loop changes it. */
function shared(): string {
  let text = 'x';
  const grow = (): void => { text += text.length; };
  [1, 2, 3].forEach(grow);
  return text;
}

function hoisted(first: boolean): string {
  var text = first ? 'first' : 'second';
  if (first) { var text = text + '!'; }
  return text || 'nothing';
}

export function main(): void {
  positions('hello');
  wide('Ä😀ß');
  log(added(4), added(60).length, added(200).slice(-9), added(200).charCodeAt(700));
  log(ordered());
  conversions();
  log(compared('a', 'b'), compared('b', 'a'), compared('a', 'a'), compared('a', 'ab'), compared('é', 'z'));
  log(chosen('one'), chosen('two'), chosen(''), chosen('four'));
  const named = new Named('<');
  log(named.rename('b'), named.rename('c'), named.name);
  log(shared(), hoisted(true), hoisted(false));
  log(typeof added(1), +added(0), -'5', !added(0), '7' > ('10' as unknown as number), 'abc'.toString(), 'abc'.valueOf());
}
