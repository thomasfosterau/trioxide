// Pairs that `JSON.stringify` writes and `console` prints, from maps and from literals.

interface Row {
  team: string;
  score: number;
  isActive: boolean;
}

const rows: Row[] = Array.from({ length: 9 }, (_, i) => ({
  team: `team ${i % 4}`,
  score: (i * 7) % 5,
  isActive: i % 3 === 0,
}));

function sums(key: keyof Row): [string, number][] {
  const found = new Map<string, number>();
  for (const row of rows) {
    const name = String(row[key]);
    found.set(name, (found.get(name) ?? 0) + row.score);
  }
  return [...found];
}

function halves(text: string): [string, string | undefined] {
  const at = text.indexOf("=");
  return at < 0 ? [text, undefined] : [text.slice(0, at), text.slice(at + 1)];
}

// Some have fewer elements, which shows.
function parts(text: string): [string, number?] {
  return text.length > 2 ? [text, text.length] : [text];
}

export function main() {
  console.log(sums("team"), sums("isActive"));
  console.log(JSON.stringify([sums("team"), sums("isActive")]));
  console.log(JSON.stringify(sums("score"), null, 2));
  console.log(halves("a=1"), halves("b"), JSON.stringify([halves("a=1"), halves("b")]));
  console.log(parts("abc"), parts("a"), JSON.stringify([parts("abc"), parts("a")]));

  const nested = new Map<string, [number, Row][]>();
  for (const row of rows.slice(0, 3)) {
    const list = nested.get(row.team) ?? [];
    list.push([row.score, row]);
    nested.set(row.team, list);
  }
  console.log([...nested], JSON.stringify([...nested.entries()]));
  const ages = new Map([["Ada", 36], ["Alan", 41]]);
  const all: { name: string; pairs: [string, number][] } = { name: "ages", pairs: [...ages] };
  all.pairs.push(["Grace", 85]);
  return [all.pairs.length, JSON.stringify(all), Object.fromEntries(all.pairs)];
}
