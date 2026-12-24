// Arrays of strings, booleans and any other values that are lists.
type Any = any;

const show = (list: Any[]) => {
  let text = list.length + ":";
  for (let i = 0; i < list.length; i++) text += (i in list ? typeof list[i] + String(list[i]) : "_") + ",";
  return text;
};

function strings() {
  const words = ["pear", "apple", "fig"];
  words.push("kiwi", "Zoo");
  const has = [words.includes("fig"), words.includes("figs"), words.indexOf("kiwi"), words.indexOf("")];
  words[0] += "s";
  words[7] = "far";
  const sorted = words.slice().sort();
  const back = words.slice(0, 5).sort((a, b) => (a < b ? 1 : -1));
  let total = "";
  for (const word of words) total += word?.[0];
  return [show(words), show(sorted), show(back), total, words.join("-"), words.join(), show(has)];
}

function booleans(n: number) {
  const sieve = new Array(n).fill(true);
  sieve[0] = sieve[1] = false;
  for (let i = 2; i * i < n; i++) {
    if (sieve[i]) for (let j = i * i; j < n; j += i) sieve[j] = false;
  }
  let count = 0;
  for (const it of sieve) if (it) count++;
  const flags: boolean[] = [];
  flags[2] = true;
  flags.push(!flags[2], !flags[0]);
  return [count, show(flags), sieve[97], sieve[n]];
}

function mixed(seed: number) {
  const list: Any[] = [1, "two", null, undefined, true, 5n, { six: 6 }];
  const object = { valueOf: () => 40, toString: () => "text" };
  list.push(object, NaN);
  list[0]++;
  list[1] += seed;
  list[7] -= 1;
  list[20] ??= "made";
  list[2] ||= "or";
  list[4] &&= "and";
  const found = [list.includes(NaN), list.indexOf(NaN), list.includes(undefined), list.indexOf(undefined)];
  return [show(list), show(found), list.join("|"), list.at(-1), list.pop(), list.shift(), list.length];
}

function text() {
  const list: Any[] = [3, 20, 100, "b", null, undefined, true, "B"];
  list[10] = -1;
  const numbers = [3, 20, 100, -5, NaN];
  numbers.push(numbers[9]);
  // `toString` can change the list.
  const changing: Any[] = [1, 2, 3];
  changing[1] = { toString: () => (changing.push("more"), (changing[2] = "new"), "!") };
  const throwing: Any[] = [{ toString() { throw new Error("no text"); } }];
  let error = "";
  try {
    error = throwing.join();
  } catch (caught) {
    error = (caught as Error).message;
  }
  return [show(list.sort()), show(numbers.sort()), changing.join(), show(changing), error];
}

function concats(unknown: Any, none: Any) {
  const list: Any[] = ["a"];
  const other = [true];
  const sparse: Any[] = [1];
  sparse[3] = 4;
  return [
    show(list.concat("b", other, unknown, none)),
    show(list.concat(sparse, unknown.length)),
    show(list.concat({ length: 2, 0: "x", [Symbol.isConcatSpreadable]: true } as Any)),
    show([1, 2].concat(unknown)),
    show([...list, ...other, ...sparse]),
  ];
}

function changes() {
  const queue = ["a", "b", "c", "d"];
  const taken = queue.splice(1, 2, "x", "y", "z");
  queue.unshift("first", ...taken);
  queue.reverse();
  const long = queue.filter((it) => it > "b");
  const lengths = queue.map((it) => it.length);
  const upper = queue.map((it) => it.toUpperCase());
  const pairs = queue.map((it, i) => (i % 2 ? it : i));
  let sum = 0;
  for (const it of lengths) sum += it;
  const joined = upper.reduce((all, it) => all + it, "");
  return [show(queue), show(taken), show(long), sum, joined, show(pairs), queue.find((it) => it > "x"), queue.some((it) => it === "")];
}

// Elements that logical assignments give a value.
function groups(words: string[]) {
  const rows: string[][] = [];
  let made = 0;
  for (const word of words) (rows[word.length] ??= (made++, [])).push(word);
  rows[1] ||= ["none"];
  rows[9] &&= ["never"];
  const kept = (rows[3] ||= ["never"]);
  rows[2] &&= rows[2].slice(1);
  let text = "";
  for (let i = 0; i < rows.length; i++) text += (rows[i]?.join("+") ?? i) + ",";
  const totals: number[] = [];
  for (const word of words) totals[word.length] = (totals[word.length] ?? 0) + 1;
  totals[0] ??= 5;
  const none = (totals[1] &&= 6);
  return [text, made, kept.length, show(totals), none];
}

// Cycles through lists of values, which the collector has to free.
function cycles(n: number) {
  let total = 0;
  for (let i = 0; i < n; i++) {
    const list: Any[] = [i];
    const read = () => list.length;
    list.push(read, { read });
    list.push(() => list);
    const [first, second] = [list[1], list[2]];
    total += first() + second.read();
  }
  return total;
}

class Point {
  x = 1;
}
// Ones that hold instances too, or that something else uses, stay objects.
function others() {
  const list: Any[] = ["a", new Point()];
  const called: Any[] = [1, function (this: Any) { return this.length; }];
  const used = ["b", "c"];
  const { length } = used;
  const copied = { list: used };
  const nested = [["d"], ["e", "f"]];
  nested[0].push(nested[1][1]);
  return [list, called[1](), length, JSON.stringify(copied), used.map(String), nested.length, nested[0].join()];
}

export function main() {
  console.log(strings());
  console.log(booleans(100));
  console.log(mixed(7));
  console.log(text());
  console.log(concats(["u", , ["v"]], null));
  console.log(changes());
  console.log(groups(["pear", "fig", "to", "kiwi", "do", "apple"]));
  console.log(cycles(2000));
  console.log(others());
}
