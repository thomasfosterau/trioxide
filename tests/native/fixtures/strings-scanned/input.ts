// Code that goes through a String by a position that it keeps in a field.

class Scanner {
  position = 0;
  #count = 0;
  constructor(readonly text: string) {}

  skip(width: number) {
    this.position += width;
  }

  take(): string {
    this.#count++;
    return this.text[this.position++];
  }

  isSpace(): boolean {
    return ' \n\t'.includes(this.text[this.position]);
  }

  word(): string {
    let word = '';
    while (this.position < this.text.length && !this.isSpace()) word += this.text[this.position++];
    while (this.isSpace()) this.position++;
    return word;
  }

  count() {
    return this.#count++ + this.#count;
  }
}

function found(all: string, texts: string[], index: number): string {
  const sought = texts[index];
  return [
    all.includes(sought),
    all.indexOf(sought),
    all.startsWith(sought),
    all.endsWith(sought),
    all.lastIndexOf(sought),
    all.includes(sought, 3),
    all.localeCompare(sought) === 0,
    all.replace(sought, '-'),
  ].join();
}

const unknown = (it: any): any => it;

export function main() {
  const scanner = new Scanner(unknown('one two\tthree\n'));
  scanner.skip(unknown(0.5) * 0);
  console.log(scanner.take(), scanner.take(), scanner.isSpace(), scanner.word(), scanner.word(), scanner.word(), scanner.position);
  console.log(scanner.isSpace(), scanner.take(), scanner.position, scanner.count(), scanner.count());

  const half = new Scanner('abc');
  half.skip(0.5);
  console.log(half.take(), half.position, half.isSpace());

  console.log(found('undefined', ['fin'], 0), found('undefined', ['fin'], 1), found('a fin', ['fin'], 1));
  const letters = 'x';
  console.log('undefined'.includes(letters[3]), 'abc'.includes(letters[3]), 'xyz'.includes(letters[0]), 'é😀'.includes('😀'[0]), 'é'.includes('é'[0]), 'e'.includes('é'[0]));
  const trimmed = (text: string) => text.trim().split(',').map((it) => it.toUpperCase()).join('|');
  console.log(trimmed(unknown(' a,b ')), trimmed(' c '));

  // Texts of lists, which could be missing.
  const lines = ['ab 1é', '', 'x\u{1f600}y'];
  const digits = (line: string) => {
    let count = 0;
    for (let i = 0; i <= line.length; i++) {
      if ('0123456789'.includes(line[i])) count++;
      if ('x'.includes(line.charAt(i))) count += 10;
      if ('é😀'.includes(line.charAt(i))) count += 100;
    }
    for (const character of line) if (' é😀'.includes(character)) count += 1000;
    return count;
  };
  const reversed = (at: number) => {
    let out = '';
    for (const character of lines[at]) out = character + out;
    return out;
  };
  const at = (line: number, index: number) => lines[line][index];
  const table = [['ab', 1], ['x', 2]] as const;
  const known = (line: string) => {
    for (const [start, value] of table) if (line.startsWith(start)) return value + start.length;
    return 0;
  };
  console.log(lines.map(digits), lines.map((_, i) => reversed(i)), lines.map(known));
  console.log(at(0, 1), at(0, 9), at(0, 0.5), at(0, -1), at(2, 1) === '\ud83d', lines[0][1] === 'b');
  for (const run of [() => digits(lines[3]), () => reversed(3), () => at(3, 1), () => at(3, 1.5), () => at(-1, -1)]) {
    try {
      console.log(run());
    } catch (error) {
      console.log((error as Error).message);
    }
  }
}
