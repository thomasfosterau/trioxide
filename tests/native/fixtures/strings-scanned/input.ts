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
}
