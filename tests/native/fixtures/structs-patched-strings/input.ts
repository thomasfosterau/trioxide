// A program that changes what strings inherit can iterate over a string and get anything.

const prototype = String.prototype as unknown as Record<string | symbol, unknown>;

export function main(): void {
  const iterator = String.prototype[Symbol.iterator];
  prototype[Symbol.iterator] = function* () { yield true; yield 1; };
  const letters: unknown[] = ["a"];
  for (const letter of "text" as Iterable<unknown>) letters.push(letter);
  prototype[Symbol.iterator] = iterator;

  const upper = String.prototype.toUpperCase;
  prototype.toUpperCase = () => 7;
  const words: unknown[] = ["a"];
  words.push("b".toUpperCase());
  prototype.toUpperCase = upper;

  console.log(letters.map((letter) => typeof letter).join(), letters.join());
  console.log(words.map((word) => typeof word).join(), words.join());
}
