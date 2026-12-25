function parse(line: string): Map<string, string> {
  const fields = new Map<string, string>();
  for (const part of line.split(";")) {
    const [name, value] = part.split("=");
    if (name && value !== undefined) fields.set(name.trim(), value.trim());
  }
  return fields;
}

function words(text: string): string[] {
  return text
    .toLowerCase()
    .split(/[^a-z']+/)
    .filter((word) => word.length > 0);
}

function show(parts: string[]): string {
  return `${parts.length}[${parts.join("|")}]`;
}

export function main(): void {
  const fields = parse("a = 1; b=2;c; d= = 3");
  for (const [name, value] of fields) console.log(name, value);
  console.log(words("The cat's hat, the CAT.  And; so on").join(" "));
  console.log(show("".split("")), show("".split(",")), show("abc".split("")));
  console.log(show(",a,,b,".split(",")), show("a--b---c".split("--")), show("abc".split("abc")));
  console.log(show("😀é".split("")), show("x1y22z".split(/\d/)), show("x1y22z".split(/\d+/)));
  console.log("a1b2".split(/(\d)/), "ab".split(/(x)?/), show("one  two".split(/\s/)));
  console.log(show("aXbxc".split(/x/i)), show("abc".split(/(?:)/)), show("".split(/x/)));
  const names = ["b", "ä", "a", "B", "A", "z", "Z", "10", "9", "résumé", "resume", "a b", "a-b"];
  console.log(names.sort((a, b) => a.localeCompare(b)).join());
  console.log("a".localeCompare("b"), "b".localeCompare("a"), "a".localeCompare("a"));
  const counts = "to be or not to be".split(" ").reduce<Record<string, number>>((all, word) => {
    all[word] = (all[word] || 0) + 1;
    return all;
  }, {});
  console.log(counts);
  const lines = "1,2,3\n4,5,6".split("\n").map((line) => line.split(",").map(Number));
  console.log(lines, lines[1]![2]! + 1);
}
