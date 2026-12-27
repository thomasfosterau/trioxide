// `groupBy` of `Object` and `Map`, and dictionaries that inherit nothing.

class Player {
  constructor(
    readonly name: string,
    readonly team: string,
    public score: number,
  ) {}
}

function players(): Player[] {
  const all: Player[] = [];
  for (let i = 0; i < 9; i++) all.push(new Player(`p${i}`, "rgb"[i % 3]!, (i * 7) % 10));
  return all;
}

function groups() {
  const all = players();
  for (const [team, own] of Map.groupBy(all, (it) => it.team)) {
    console.log(team, own.length, own.map((it) => it.name).join());
  }
  const byScore = Object.groupBy(all, ({ score }) => (score > 5 ? "high" : "low"));
  console.log(byScore.high?.length, byScore.low?.[0]!.name, Object.keys(byScore));
  byScore.low![0]!.score = 100;
  console.log(all[0]!.score, byScore);
  const totals = Object.entries(Object.groupBy(all, (it) => it.team)).map(([team, own]) => ({
    team,
    sum: own!.reduce((sum, it) => sum + it.score, 0),
  }));
  console.log(totals, JSON.stringify(byScore));
}

function bare() {
  const items: Record<string, Player> = Object.create(null);
  for (const [i, name] of "a toString b constructor 7".split(" ").entries()) {
    items[name] = new Player(name, "t", i);
  }
  const names = "a toString valueOf hasOwnProperty constructor __proto__ 7 zz".split(" ");
  for (const name of names) {
    console.log(name, name in items, items[name]?.score, Object.hasOwn(items, name));
  }
  console.log(Object.keys(items), items, JSON.stringify(items));
  for (const name of names) if (name !== "a") delete items[name];
  for (const name in items) console.log(name, items[name]!.name);
  const copy = { ...items, b: new Player("b", "t", 2) };
  console.log(Object.keys(copy).length, copy);
  const counts: Record<string, number> = Object.create(null);
  for (const word of "a b a c toString a".split(" ")) counts[word] = (counts[word] ?? 0) + 1;
  console.log(counts);
  let either: Record<string, number> = {};
  either["x"] = 1;
  if (counts["a"]! > 2) either = Object.create(null);
  either["y"] = 2;
  console.log(either);
}

export function main() {
  groups();
  bare();
}
