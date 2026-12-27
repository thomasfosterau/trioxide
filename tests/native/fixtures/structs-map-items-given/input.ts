// Arrays that code without types gets from `Map`s and `Set`s that have them.

class Row {
  constructor(
    public name: string,
    public size: number,
  ) {}

  get double(): number {
    return this.size * 2;
  }
}

function look(value: any): string {
  value.push?.("pushed");
  return value.map((it: any) => (Array.isArray(it) ? `[${it.join("=")}]` : String(it?.name ?? it))).join();
}

const sizes = new Map<string, number>();
const rows = new Map<number, Row>();
const seen = new Set<string>();

export function main() {
  for (const word of ["a", "bc", "a", "def"]) {
    sizes.set(word, (sizes.get(word) ?? 0) + word.length);
    rows.set(word.length, new Row(word, word.length));
    seen.add(word);
  }
  const all: unknown[] = [[...sizes], [...sizes.keys()], [...sizes.values()], [...seen], [1, ...seen, "end"]];
  const lines = all.map(look);
  lines.push(look([...rows.values()]), look([...rows.keys(), , ...seen]));
  const given: any = [...rows];
  given[0][1].size = 40;
  lines.push(`${rows.get(1)!.double} ${given[0][1] === rows.get(1)} ${given[1][1].double}`);
  const empty: any = [...new Map<string, number>()];
  lines.push(String(empty.length), look([...seen.values()]), look([...seen.entries()]));
  return [lines, [...sizes].length];
}
