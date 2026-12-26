// Characters outside of the Basic Multilingual Plane: in the names of groups, and where a search
// starts in the middle of one.
function from(regexp: RegExp, text: string, index: number): void {
  regexp.lastIndex = index;
  const found = regexp.exec(text);
  console.log(regexp.source, regexp.flags, found && [found[0], found.index], regexp.lastIndex);
}

/** Halves of pairs, characters outside ASCII that may be left out, and `\u{2}` without the flag `u`. */
function escapes(): void {
  const texts = ["\ud83d", "\udc38", "\ud83d\u3042\ud83d", "\u{1f438}", "a", "", "A", "uuuu", "u{4A}", "auuub"];
  const unicode = [
    "\\ud83d\\udc38?", "\\u3042?", "é*", "\\ud83d\\u3042*", "\\ud83d\\u{3042}*", "\\ud83d\\u{dc38}", "\\u{d83d}*",
    "[\\ud83d\\u3042]*", "\\ud83d+\\u3042", "(?<=\\ud83d)\\u3042",
  ];
  const others = ["\\u{4}", "\\u{4A}", "[\\u{41}]", "[\\u{41}]*", "a\\u{3}b", "\\u{3}?", "\\u", "(?<\\u{61}>u)\\k<a>"];
  for (const [flags, patterns] of [["u", unicode], ["", others]] as const) {
    for (const pattern of patterns) {
      const found = texts.map((text) => new RegExp(pattern, flags).exec(text));
      console.log(pattern, JSON.stringify(found.map((it) => it && [it.index, it[0]])));
    }
  }
  console.log(/\u{3}/.test("uuu"), /\ud83d\u3042/u.test("\ud83d\u3042"), /é?/.exec("a")?.index);
}

export function main(): void {
  escapes();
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
