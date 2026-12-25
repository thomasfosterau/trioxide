// Values that are a Number, a Boolean or a String, or `undefined`.

function firstLetter(text: string): string | undefined {
  if (text.length > 0) return text[0];
}

function half(value: number): number | undefined {
  if (value % 2 === 0) return value / 2;
  return undefined;
}

function isLong(text: string): boolean | undefined {
  if (text === '') return;
  return text.length > 3;
}

class Token {
  text: string | undefined;
  position: number | undefined;
  isLast: boolean | undefined;
  constructor(text?: string) {
    this.text = text;
  }
}

function describe(token: Token): string {
  return `${token.text}@${token.position}:${token.isLast}`;
}

function count(text: string): string {
  let last: string | undefined;
  let run = 0;
  let out = '';
  for (let i = 0; i <= text.length; i++) {
    const letter = text[i];
    if (letter === last) {
      run++;
      continue;
    }
    if (last !== undefined) out += last + run;
    last = letter;
    run = 1;
  }
  return out;
}

function attempt(action: () => unknown): string {
  try {
    return String(action());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

export function main() {
  const lines: string[] = [];
  const log = (...values: unknown[]) => {
    lines.push(values.map((it) => `${typeof it} ${String(it)}`).join(', '));
  };

  const words = ['apple', '', 'fig', 'être', '日本'];
  for (const word of words) {
    const letter = firstLetter(word);
    const long = isLong(word);
    log(letter, long, half(word.length));
    log(letter === 'a', letter !== 'a', letter == null, letter != undefined);
    log(letter ? 'some' : 'none', long ? 'long' : 'short', !letter, !long);
    log(letter ?? 'nothing', long ?? 'unknown', half(word.length) ?? -1);
    log(letter || 'empty', letter && letter + '!', long || false, long && 1);
    log('letter ' + letter, `long ${long} half ${half(word.length)}`);
    log(long === true, long === false, long === undefined, letter === word);
    log(typeof letter, typeof long, letter?.length, letter?.toUpperCase());
    if (letter !== undefined) log(letter.length, letter.charCodeAt(0), letter + letter);
    if (long !== undefined) log(!long);
  }

  const flags = [true, false, true];
  for (let i = -1; i < 5; i++) log(flags[i], words[i], words[i] === flags[i]);
  let copied: string | undefined = words[0];
  copied = words[9];
  log(copied, copied === undefined);
  copied = 'again';
  log(copied, copied.length);

  const token = new Token();
  log(describe(token), token.text === undefined);
  token.text = 'let';
  token.position = 4;
  token.isLast = false;
  log(describe(token), token.text.length + token.position);
  token.text = undefined;
  token.isLast = words.length > 2;
  log(describe(token), describe(new Token('x')));

  log(count('aaabccdddd'), count(''), count('z'));
  log(attempt(() => words[7].length));
  log(attempt(() => words[8].slice(1)));
  log(attempt(() => firstLetter('')!.charCodeAt(0)));

  let changed = firstLetter('abc');
  const before = changed + (changed = firstLetter('')) + (changed = 'q');
  log(before, changed);
  return lines.join('\n');
}
