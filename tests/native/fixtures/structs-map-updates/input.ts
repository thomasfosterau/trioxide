// `map.set(key, map.get(key) + 1)` finds the entry once, also if what is added changes the map.

interface Row {
  team: string;
  score: number;
}

class Tally {
  counts = new Map<string, number>();
  #texts = new Map<number, string>();

  add(row: Row): void {
    this.counts.set(row.team, (this.counts.get(row.team) ?? 0) + row.score);
    this.#texts.set(row.score, (this.#texts.get(row.score) || "-") + row.team);
  }

  // Starts over within the sum.
  replace(row: Row): void {
    this.counts.set(row.team, (this.counts.get(row.team) ?? 0) + this.restart());
  }

  restart(): number {
    this.counts = new Map([["new", 1]]);
    return 100;
  }

  shown(): unknown {
    return [[...this.counts], [...this.#texts]];
  }
}

const rows: Row[] = Array.from({ length: 30 }, (_, i) => ({ team: `t${(i * 5) % 11}`, score: i % 4 }));

function changing(change: (map: Map<string, number>) => number): unknown {
  const map = new Map([["a", 1], ["b", 2]]);
  map.set("a", (map.get("a") ?? 0) + change(map));
  map.set("c", (map.get("c") ?? 0) + change(map));
  return [...map];
}

async function waiting(): Promise<unknown> {
  const map = new Map<string, number>();
  const add = async (key: string) => map.set(key, (map.get(key) ?? 0) + (await Promise.resolve(1)));
  await Promise.all([add("x"), add("x"), add("y")]);
  for (const key of ["x", "y", "z"]) map.set(key, (map.get(key) ?? 0) + (await Promise.resolve(5)));
  return [...map];
}

export async function main() {
  const tally = new Tally();
  for (const row of rows) tally.add(row);
  console.log(tally.shown());
  const { counts } = tally;
  tally.replace(rows[0]);
  console.log(tally.shown(), counts.get("t0"));

  console.log(changing((map) => (map.delete("a") ? 10 : 20)));
  console.log(changing((map) => (map.clear(), 5)));
  console.log(changing((map) => map.set("a", 50).size));
  console.log(
    changing((map) => {
      for (let i = 0; i < 20; i++) map.set(`k${i}`, i);
      for (let i = 0; i < 18; i++) map.delete(`k${i}`);
      return 1;
    }),
  );

  const numbers = new Map<number, number>();
  for (const key of [0, -0, NaN, 1.5, NaN, 0]) numbers.set(key, (numbers.get(key) ?? 0) + 1);
  console.log([...numbers], Object.is([...numbers.keys()][0], 0));

  const lists = new Map<string, Row[]>();
  for (const row of rows) lists.set(row.team, (lists.get(row.team) ?? []).concat(row));
  let key = "p";
  const letters = new Map<string, string>();
  for (let i = 0; i < 3; i++) letters.set(key, (letters.get(key) ?? "") + (key = i % 2 ? "p" : "q"));
  return [[...lists].map(([team, all]) => `${team}:${all.length}`), [...letters], await waiting()];
}
