// Dictionaries whose names are chosen among a few: the code expects each where a literal put it.
type Kind = 'circle' | 'square' | 'line' | 'point';

const sides: Record<Kind, number> = { circle: 0, square: 4, line: 1, point: 0 };
const kinds: Kind[] = ['line', 'square', 'point', 'circle', 'square'];

function total(of: Record<Kind, number>): number {
  let sum = 0;
  for (const kind of kinds) sum = sum * 10 + of[kind];
  return sum;
}

function count(all: readonly Kind[]): Partial<Record<Kind, number>> {
  const counts: Partial<Record<Kind, number>> = { circle: 0, square: 0 };
  for (const kind of all) counts[kind] = (counts[kind] ?? 0) + 1;
  return counts;
}

const names: Record<Kind, string> = { point: 'Point', line: 'Line', circle: 'Circle', square: 'Square' };
const later: Record<Kind, string> = { square: 's', circle: 'c', line: 'l', point: 'p' };

function describe(of: Record<Kind, string>): string {
  return kinds.map((kind) => of[kind]).join(' ');
}

export function main(): void {
  console.log(total(sides));
  sides[kinds[1]!] = 3;
  sides[kinds[3]!] += 2;
  console.log(total(sides), sides);

  // The others move up once the first is deleted, and it comes last if it is added again.
  const counts = count(kinds);
  console.log(counts, Object.keys(counts));
  delete counts[kinds[3]!];
  console.log(counts[kinds[0]!], counts[kinds[3]!], kinds[3]! in counts);
  counts[kinds[3]!] = 9;
  console.log(counts, counts[kinds[3]!], counts[kinds[1]!]);

  console.log(describe(names), describe(later), describe({ ...later, line: '-' }));
  for (const kind of kinds) delete (later as Partial<Record<Kind, string>>)[kind];
  console.log(later, later[kinds[0]!]);
}
