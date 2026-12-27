// `split` at constants that hold regular expressions, and one that has other flags of its own.

const spaces = /\s+/;
const marks = /([,;])|\s+(x)?/g;
const sticky = /-/y;
const patched = /b/;
const text = "-";

function splitAtConstants(line: string): string[] {
  const out: string[] = [];
  for (const word of line.split(spaces)) out.push(word.toUpperCase());
  for (const part of line.split(marks)) out.push(typeof part === "string" ? part : "none");
  for (const part of line.split(/(a)|[ ;]/)) out.push(typeof part === "string" ? part : "neither");
  for (const part of line.split(sticky)) out.push(`<${part}>`);
  for (const part of line.split(patched)) out.push(`(${part})`);
  for (const part of line.split(text)) out.push(`[${part}]`);
  return out;
}

export function main() {
  console.log(splitAtConstants("a b;c  x-d"), splitAtConstants(""));
  Object.defineProperty(patched, "flags", { value: "i" });
  console.log(splitAtConstants("aBb,c"), marks.lastIndex, sticky.lastIndex);
}
