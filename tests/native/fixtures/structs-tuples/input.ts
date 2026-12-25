type Entry = [string, number];

function pair(name: string, value: number): Entry {
  return [name, value];
}

function swap([name, value]: Entry): [number, string] {
  return [value, name];
}

function range(values: number[]): [number, number, boolean] {
  let low = Infinity;
  let high = -Infinity;
  for (const value of values) {
    low = Math.min(low, value);
    high = Math.max(high, value);
  }
  return [low, high, values.length > 2];
}

function divide(a: number, b: number): [number, number] {
  return [Math.floor(a / b), a % b];
}

function defaults(list: string[]): string {
  const [first = "none", second = "nothing", , fourth] = list;
  return `${first} ${second} ${fourth}`;
}

function maybe(name: string): [string, number] | undefined {
  return name === "" ? undefined : [name, name.length];
}

function changed(): string {
  const entry: [string, number] = ["a", 1];
  entry[1] += 4;
  entry[0] = entry[0] + "!";
  entry[1]++;
  return `${entry[0]} ${entry[1]}`;
}

function sorted(): string {
  const entries: [string, number][] = [];
  for (const word of ["pear", "fig", "apple", "kiwi"]) {
    entries.push([word, word.length]);
  }
  entries.sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  let log = "";
  for (const [word, length] of entries) {
    log += `${word}${length} `;
  }
  for (const entry of entries) {
    log += entry[0][0];
  }
  return log;
}

function maps(): string {
  const ages = new Map<string, number>([["ann", 30], ["bob", 25]]);
  const pairs: [string, number][] = [["cat", 3], ["dog", 5]];
  const animals = new Map(pairs);
  const entries = [...ages, ...animals];
  entries.sort(([, a], [, b]) => a - b);
  const names = Array.from(ages).map(([name]) => name);
  const grid = new Map([[1, 2], [3, 4]]);
  return `${entries.map(([name, age]) => `${name}=${age}`).join()} ${names.join()} ${grid.get(3)}`;
}

function described(name: string): string {
  try {
    const [text, length] = maybe(name)!;
    return `${text}:${length}`;
  } catch (error) {
    return String(error instanceof TypeError);
  }
}

function dynamic(): string {
  // These need an array.
  const mixed: [string, number, boolean] = ["x", 1, true];
  const printed: (string | number)[] = ["y", 2];
  let log = "";
  for (let index = 0; index < mixed.length; index++) {
    log += `${mixed[index]} `;
  }
  return `${log}${JSON.stringify(printed)} ${printed.length}`;
}

interface Row {
  id: number;
  tag: string;
}

function nested(): string {
  const rows: [Row, number[]][] = [
    [{ id: 1, tag: "a" }, [1, 2]],
    [{ id: 2, tag: "b" }, []],
  ];
  rows[0]![1].push(3);
  rows[1]![0].tag = "c";
  return rows.map(([row, values]) => `${row.id}${row.tag}${values.length}`).join();
}

export function main(): void {
  const [name, value] = pair("n", 7);
  console.log(name, value);
  const [number, text] = swap(["s", 8]);
  console.log(number, text);
  const [low, high, isLong] = range([4, 2, 9]);
  console.log(low, high, isLong);
  const [quotient, remainder] = divide(17, 5);
  console.log(quotient, remainder);
  console.log(defaults([]), defaults(["a"]), defaults(["a", "b", "c", "d"]));
  console.log(changed());
  console.log(sorted());
  console.log(maps());
  console.log(described("four"), described(""));
  console.log(dynamic());
  console.log(nested());
}
