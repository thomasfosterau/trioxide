// Characters outside of the Basic Multilingual Plane: in the names of groups, and where a search
// starts in the middle of one.
function from(regexp: RegExp, text: string, index: number): void {
  regexp.lastIndex = index;
  const found = regexp.exec(text);
  console.log(regexp.source, regexp.flags, found && [found[0], found.index], regexp.lastIndex);
}

export function main(): void {
  console.log("brown fox".match(/(?<𝓑𝓻>brown) (?<狸>fox)/)!.groups);
  console.log("brown fox".match(new RegExp("(?<\\u{1d4d1}\\ud835\\udcfb>brown) (?<\\u72f8>fox)", "u"))!.groups);
  console.log("aa".replace(/(?<𝓑>a)\k<𝓑>/, "[$<𝓑>]"));
  for (const flags of ["gu", "yu", "gv", "g", "y"]) {
    from(new RegExp(".", flags), "\u{1f600}b", 1);
    from(new RegExp("b", flags), "\u{1f600}b", 1);
    from(new RegExp("", flags), "\u{1f600}b", 1);
  }
  // Sets whose operands have characters that only match without case.
  console.log(/^[\q{sk}--\q{ſK}]$/iv.test("sk"), /[\p{gc=Lu}&&a]/iv.test("a"), /[\p{Any}--\q{K}]/iv.test("k"));
  console.log(/^[\w--[a-c]]+$/iv.test("XYZ"), /^[\w--[a-c]]+$/iv.test("XYB"), /[^\P{Lu}]/v.test("a"));
}
