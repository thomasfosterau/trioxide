// Characters of a String that go to a list or `Set`.

const digits = (text: string): number[] => [...text].map(Number);
const reversed = (text: string): string => [...text].reverse().join('');

function board(cells: string): number[][] {
  return Array.from({ length: 3 }, (_, row) => [...cells.slice(row * 3, row * 3 + 3)].map(Number));
}

function counts(text: string): Map<string, number> {
  const counts = new Map<string, number>();
  for (const character of [...text]) counts.set(character, (counts.get(character) ?? 0) + 1);
  return counts;
}

function added(first: string, second: string): string[] {
  const all = ['<', ...first, '|', ...second, '>'];
  all.push(...second, '.');
  return all;
}

function message(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
}

export function main() {
  console.log(digits('1203'), digits(''), digits('4x').map(Number.isNaN).join());
  const rows = board('123456789');
  rows[1][1] = 0;
  console.log(rows, rows.map((row) => row.join('')).join('/'));
  console.log([...counts('mississippi')].map(([name, count]) => `${name}${count}`).join());
  console.log(added('ab', 'é😀').join(' '), added('', '').length);

  // Pairs of surrogates are one character, lone ones are too.
  const mixed = 'a😀\ud83dé\ude00z';
  console.log([...mixed].length, mixed.length, reversed('a😀b'), [...mixed].map((it) => it.length).join());
  console.log(Array.from(mixed).map((it) => it.codePointAt(0)!.toString(16)).join());

  const letters = new Set('hello');
  letters.add('!');
  console.log(letters.size, letters.has('l'), letters.has('x'), [...letters].join(''), new Set('').size);
  const vowels = new Set([...'aeiou']);
  console.log([...'typescript'].filter((it) => vowels.has(it)).length, Array.from('abc', (it) => it + it).join());

  // Texts with a few values, and those that change while something goes through them.
  const direction = 'NESW'.slice(1) as string;
  for (const it of [...direction]) console.log(it === 'E' ? 'east' : it.toLowerCase());
  let text = 'abc';
  const copied = [...text, (text = 'xyz'), ...text];
  console.log(copied.join());

  const words: string[] = ['one'];
  console.log(message(() => [...words[0]].length), message(() => [...words[1]].length));
  const maybe = (text?: string) => [...(text ?? 'none')].length + new Set(text).size;
  console.log(maybe(), maybe('three'));
  const untyped: any = [...'ab'];
  untyped.push(1);
  console.log(untyped, Array.isArray(untyped), [...('ab' as string | string[])].concat('c'));
}
