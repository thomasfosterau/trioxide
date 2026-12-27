// Groups by anything, and what dictionaries that inherit nothing lack.

class Player {
  constructor(
    readonly name: string,
    readonly score: number,
  ) {}
}

function keys() {
  console.log(Object.groupBy([5, 4, 3], (n, i) => n * 10 + i));
  console.log(Map.groupBy(new Set(["a", "bb", "cc"]), (it) => it.length));
  console.log(Map.groupBy([0, -0, NaN, NaN], (it) => it));
  const odd = Object.groupBy(["toString", "constructor", "a"], (it) => it);
  console.log(Object.keys(odd), "valueOf" in odd, odd.a);
  console.log(Object.groupBy([], () => "none"));
  try {
    Object.groupBy([1, 2], (it) => {
      if (it === 2) throw new Error("no");
      return "one";
    });
  } catch (error) {
    console.log((error as Error).message);
  }
}

function bare() {
  const items: Record<string, Player> = Object.create(null);
  for (const [i, name] of ["a", "toString", "b", "constructor", "7"].entries()) {
    items[name] = new Player(name, i);
  }
  for (const name of ["a", "toString", "valueOf", "hasOwnProperty", "constructor", "7", "zz"]) {
    console.log(name, name in items, items[name]?.score, Object.hasOwn(items, name));
  }
  console.log(Object.keys(items), items, JSON.stringify(items));
  delete items["toString"];
  console.log("toString" in items, items["toString"]);
  for (const name in items) console.log(name, items[name]!.name);
  const copy = { ...items };
  console.log(Object.keys(copy).length, "valueOf" in copy, "valueOf" in items);
  try {
    console.log(items.hasOwnProperty("a"));
  } catch (error) {
    console.log(error instanceof TypeError);
  }
  const counts: Record<string, number> = Object.create(null);
  for (const word of "a b a c toString a".split(" ")) counts[word] = (counts[word] ?? 0) + 1;
  console.log(counts);
  let either: Record<string, number> = {};
  either["x"] = 1;
  console.log("toString" in either);
  if (counts["a"]! > 2) either = Object.create(null);
  either["y"] = 2;
  console.log(either, "toString" in either);
}

export function main() {
  keys();
  bare();
}
