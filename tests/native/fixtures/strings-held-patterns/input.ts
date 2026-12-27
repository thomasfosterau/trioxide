var spaces = /[ \t]+/;
const words = /[a-z]+/g;
const parts = /(-)|(\+)/;
const sticky = /a/y;
export const shown = /,/;

/** Splits at patterns that variables hold, and goes through what they match. */
function counted(text: string): unknown[] {
  let length = 0;
  for (const word of text.split(spaces)) length += word.length;
  for (const word of text.match(words) || []) length += word.length;
  for (var part of text.split(shown)) length += part.length;
  return [length, spaces.test(text), text.split(parts), text.split(sticky)];
}

function empty(): unknown[] {
  const none: RegExp = /(?:)/;
  return ["abc".split(none), "".split(none), "".split(spaces)];
}

/** One that splits in its own way. */
function patched(text: string): string[] {
  const own = /b/;
  (own as any)[Symbol.split] = (it: string) => [`own ${it}`];
  return text.split(own);
}

function used(text: string): unknown[] {
  words.lastIndex = 2;
  const found = text.split(words);
  return [found, words.lastIndex];
}

export function main(): void {
  console.log(counted("one two,  three-four+five a b"), counted("héllo wörld, a"), counted(""));
  console.log(empty(), patched("abc"), used("ab 1 cd 2"));
}
