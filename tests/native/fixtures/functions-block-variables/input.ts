type Make = () => number;

/** The same `var` in one loop after another. */
function after(values: number[]): number {
  var total = 0;
  for (var i = 0; i < values.length; i++) total += values[i];
  for (var i = values.length - 1; i >= 0; i--) total -= values[i] * i;
  for (var value of values) total += value;
  for (var value of new Set(values)) total += value;
  for (var name in { a: 1, b: 2 }) total += name.length;
  return total;
}

/** What a loop leaves in its variable, or in one that it gives no value. */
function left(values: number[]): unknown[] {
  for (var i = 0; i < values.length; i++) var last = values[i];
  const kept: unknown[] = [i, last];
  for (var value of values) {
    var seen;
    kept.push(seen);
    if (value > 1) seen = value;
  }
  return [...kept, value];
}

/** The same without a list that hides what the variable is. */
function lastOf(values: number[]): number | undefined {
  for (var i = 0; i < values.length; i++) var last = values[i];
  return last;
}

/** A block in another one with the same variable, which changes that of the outer. */
function nested(flag: boolean): number {
  {
    var x = 1;
    if (flag) {
      var x = 2;
      x++;
    }
    return x;
  }
}

/** Functions of all iterations share the variable. */
function shared(values: number[]): number[] {
  const functions: Make[] = [];
  for (var value of values) functions.push(() => value);
  for (var i = 0; i < 2; i++) {
    var doubled = i * 2;
    functions.push(() => i + doubled);
  }
  return functions.map((it) => it());
}

/** A use before the declaration, and one in a function that is called before it. */
function early(): unknown[] {
  const found: unknown[] = [before(), later];
  if (found.length) {
    var later = 1;
    found.push(later);
  }
  {
    var other = 2;
    found.push(other);
  }
  function before(): unknown {
    return [typeof other, later];
  }
  return found;
}

function chosen(kind: string): unknown {
  switch (kind) {
    case "a":
      var found = 1;
      return found;
    case "b":
      var found = 2;
      return found + 1;
    default:
      return found;
  }
}

/** Only named like `eval`, which could use every variable around it. */
const retrieval = (text: string): string => text.trim();

/** `Map`s and lists that such loops go through. */
function grouped(words: string): string[] {
  var places = new Map();
  for (var word of retrieval(words).split(" ")) {
    var known = places.get(word);
    if (known) known.push(word.length);
    else places.set(word, [word.length]);
  }
  var texts = [];
  for (var [key, lengths] of places) {
    var sum = 0;
    for (var length of lengths) sum += length;
    texts.push(`${key}:${sum}`);
  }
  for (var index of places.get("a") || []) texts.push(String(index + 1));
  return texts;
}

function entries(words: string): string[] {
  var texts = [];
  for (var entry of new Map(words.split(" ").map((it) => [it, it.length]))) texts.push(`${entry[0]}=${entry[1]}`);
  return texts;
}

for (var i = 0; i < 2; i++) console.log("module", i);
for (var i = 5; i < 6; i++) console.log("module", i);

function twice(pairs: number[][]): number[] {
  const seen = [];
  for (var [it, it] of pairs) seen.push(it);
  return seen;
}

export function main(): void {
  console.log(twice([[1, 2], [3, 4]]));
  console.log(lastOf([]), lastOf([4, 5]));
  console.log(after([1, 2, 3]), left([1, 2, 3]), left([]));
  console.log(nested(true), nested(false), shared([1, 2]), early());
  console.log(chosen("a"), chosen("b"), chosen("c"));
  console.log(grouped("a bc a def bc a"), entries("a bc a"));
}
