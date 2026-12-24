// Arrays of Booleans and of Strings, which are stored as Rust types of their own.

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function sieve(limit: number): string {
  const prime = new Array<boolean>(limit).fill(true);
  prime[0] = prime[1] = false;
  for (let i = 2; i * i < limit; i++) {
    if (prime[i]) {
      for (let j = i * i; j < limit; j += i) {
        prime[j] = false;
      }
    }
  }
  const found: string[] = [];
  for (let i = 0; i < limit; i++) {
    if (prime[i]) {
      found.push(`${i}`);
    }
  }
  return found.join();
}

function booleans(): string {
  const flags = [true, false, 1 < 2];
  const shown: unknown[] = [];
  shown.push(flags.length, flags.join("|"), flags.indexOf(false), flags.includes(true));
  shown.push(flags[1], flags[7], flags[7] === undefined, flags[0] === true, !flags[1]);
  shown.push(flags[0] ? "yes" : "no", flags[9] ? "yes" : "no", typeof flags[0], typeof flags[9]);
  shown.push(flags[9] ?? "none", flags[1] ?? "none", flags[1] || "falsy", flags[0] && "truthy");
  flags[1] = !flags[1];
  flags[4] = false;
  shown.push(flags.length, 3 in flags, 4 in flags, flags.join());
  for (const flag of flags) {
    shown.push(flag);
  }
  flags[3] ??= true;
  flags[4] ||= true;
  flags[0] &&= false;
  shown.push(flags.pop(), flags.shift(), flags.at(-1), flags.at(9));
  shown.push(flags.map((flag) => !flag).join());
  shown.push(flags.filter((flag) => flag).length, flags.find((flag) => !flag));
  shown.push(flags.some((flag) => !flag), flags.every((flag) => flag));
  shown.push(flags.reduce((all, flag) => all && flag), flags.reduce((n, flag) => n + (flag ? 1 : 0), 0));
  shown.push([true, false, true, false].sort().join(), Number(flags[0]) + 1);
  shown.push(flags.concat([false], true).join(), [...flags, false].reverse().join());
  return shown.map(String).join(" ");
}

function strings(): string {
  const words = ["oak", "ash", "é", "日本", ""];
  const shown: unknown[] = [];
  shown.push(words.length, words.join("-"), words.indexOf("ash"), words.includes("elm"));
  shown.push(words[0].length, words[3].length, words[4].length, words[2] + words[3]);
  shown.push(words[0] === "oak", words[0] !== words[1], words[0] < words[1], words[9] === undefined);
  shown.push(words[4] ? "yes" : "no", words[0] ? "yes" : "no", words[9] ?? "none", words[4] || "empty");
  shown.push(typeof words[0], typeof words[9], words[0][1], words[0].toUpperCase());
  words[0] += "s";
  words[1] = `${words[1]}${words.length}`;
  words[6] = typeof words;
  shown.push(words.length, 5 in words, words.join());
  for (const word of words) {
    shown.push(word === undefined ? "hole" : word.length);
  }
  words[5] ??= "filled";
  words[4] ||= "was empty";
  words[2] &&= "e";
  shown.push(words.sort().join(), words.reverse().join(), words.slice(1, 3).join());
  shown.push(words.pop(), words.shift(), words.at(-1), words.at(20));
  shown.push(words.map((word) => word + "!").join(), words.map((word) => word.length).join());
  shown.push(words.filter((word) => word.length > 2).join(), words.find((word) => word > "f"));
  shown.push(words.find((word) => word === "missing"), words.findIndex((word) => word === "e"));
  shown.push(words.reduce((all, word) => all + word), words.reduce((n, word) => n + word.length, 0));
  shown.push(words.sort((a, b) => b.length - a.length || (a < b ? -1 : 1)).join());
  shown.push(words.splice(1, 2, "x", "y").join(), words.concat("z", ["w"]).join());
  words.unshift(...["first", "second"]);
  words.push("third", "fourth");
  words.forEach((word, index) => shown.push(word + index));
  return shown.map(String).join(" ");
}

function letters(text: string): string {
  const seen: string[] = [];
  for (const letter of text) {
    if (!seen.includes(letter)) {
      seen.push(letter);
    }
  }
  return seen.sort().join("");
}

function missing(words: string[]): number {
  return words[3].length;
}

function sums(): string {
  const lengths: number[] = [];
  const words = ["a", "bb", "ccc"];
  for (let i = 0; i < words.length; i++) {
    lengths.push(words[i].length);
  }
  const numbers = [0, -0, 1.5, -7, 4294967295, 4294967296, 1e21, NaN, Infinity];
  const texts: string[] = [];
  for (const number of numbers) {
    texts.push("n" + number);
  }
  return lengths.join() + " " + texts.join() + " " + ("long".repeat(10) + 12345) + " " + ("é" + 7);
}

// Neither of these is only Strings or only Booleans.
function mixed(): string {
  const values = ["a", true, 1];
  const nullable: (string | null)[] = ["a", null];
  nullable.push("b");
  return values.join() + nullable.join() + String(nullable[1]);
}

export function main(): void {
  console.log(sieve(60));
  console.log(booleans());
  console.log(strings());
  console.log(letters("the quick brown fox 日本 日"));
  console.log(missing(["a", "b", "c", "four"]), attempt(() => missing(["a"])));
  console.log(sums());
  console.log(mixed());
}
