// The parts of `text.split(separator)` are taken one after the other where nothing needs the list.
// Texts that aren't Latin-1, empty separators and separators that overlap give the same parts.

const rows = ["a,b,c", "d,e", "", ",", "1,2,3,4", "é,ü,漢字", "x"];
const log: string[] = [];

function note(text: string): string {
  log.push(text);
  return text;
}

function patterns(row: string): string {
  const [id, name = "none", ...rest] = row.split(",");
  const [, second] = row.split(",");
  const [, , ...others] = row.split(note(","));
  return `${id}|${name}|${rest.join("+")}|${rest.length}|${second}|${others.length}`;
}

function defaults(row: string): string {
  const [first = note("first"), third = note("second")] = row.split(note(","));
  return first + third;
}

function elements(row: string): string {
  const last = row.split(",").at(-1);
  const popped = row.split(",").pop();
  const shifted = row.split(",").shift();
  return [
    row.split(",")[0],
    row.split(",")[2],
    row.split(",").at(1),
    last,
    popped,
    shifted,
    row.split(",").length,
  ].join("|");
}

function loops(text: string, separator: string): string {
  let out = "";
  outer: for (const part of text.split(separator)) {
    if (part === "skip") continue;
    for (const letter of part.split("")) {
      if (letter === "!") break outer;
      out += letter + ".";
    }
    out += "/";
  }
  return out;
}

function changed(): string {
  let text = "a b c";
  const seen: string[] = [];
  for (const word of text.split(" ")) {
    text += " d";
    seen.push(word);
  }
  return seen.join() + text;
}

function closures(text: string): string[] {
  const made: (() => string)[] = [];
  for (const word of text.split(" ")) made.push(() => word);
  return made.map((it) => it());
}

function chains(row: string): string {
  const numbers = row.split(",").map(Number);
  const trimmed = row.split(",").map((it, index) => it.trim() + index);
  const kept = row.split(",").filter(Boolean);
  const longer = row.split(",").filter((it, index) => it.length > index);
  let count = 0;
  row.split(",").forEach((it, index) => {
    count += it.length * index;
  });
  const joined = row
    .split(",")
    .map((it) => `<${it}>`)
    .join("");
  const all = row.split(",").map((it, _, whole) => it + whole.length);
  return `${numbers.join()} ${trimmed.join()} ${kept.join()} ${longer.length} ${count} ${joined} ${all.join()}`;
}

function overlapping(): string {
  const parts: string[] = [];
  for (const part of "aaaaa".split("aa")) parts.push(`(${part})`);
  return `${parts.join("")} ${"aaa".split("aa").at(-1)} ${"".split("").length} ${"".split("").pop()} ${"".split("")[0]} ${"ab".split("")[1]}`;
}

function thrown(text: string): string {
  try {
    text.split(",").map((it) => {
      if (it === "2") throw new Error(`no ${it}`);
      return note(it);
    });
    return "fine";
  } catch (error) {
    return (error as Error).message;
  }
}

function maybe(text: string | undefined): string {
  try {
    const [first] = text!.split(",");
    return first!;
  } catch (error) {
    return (error as Error).message;
  }
}

function unique(text: string): number {
  return new Set(text.split(" ")).size + [...text.split(" ")].length;
}

export function main(): void {
  for (const row of rows) {
    console.log(patterns(row));
    console.log(defaults(row));
    console.log(elements(row));
    console.log(chains(row));
    console.log(thrown(row));
  }
  console.log(loops("ab,skip,漢c,d!e,f", ","), loops("a--b--", "--"), loops("abc", ""));
  console.log(changed(), closures("x y z").join(), overlapping());
  console.log(maybe("q,r"), maybe(undefined), unique("a b a"));
  console.log(log.join());
}
