// The properties of RegExp that hold the last match. Node's console.log matches expressions of
// its own, so they are read before anything is printed.

const legacy = RegExp as unknown as Record<string, string>;
const out: string[] = [];

function note(label: string): void {
  const names = ["$1", "$2", "$9", "lastMatch", "$&", "lastParen", "$+", "leftContext", "$`", "rightContext", "$'", "input", "$_"];
  out.push(`${label}: ${names.map((name) => `<${legacy[name]}>`).join(" ")}`);
}

export function main(): void {
  /(b)(c)?/.exec("abd");
  note("exec");
  /x/.test("other");
  note("no match");
  "foo-bar".replace(/(\w)-(\w)/g, () => legacy.$2 + legacy.$1);
  note("replace");
  "a1b2".match(/([a-z])(\d)/g);
  note("match");
  "q,r;s".split(/([,;])/);
  note("split");
  "hay needle".search(/(n)e/);
  note("search");
  [..."zz1".matchAll(/(z)/g)];
  note("matchAll");
  legacy.input = "own";
  legacy.$1 = "ignored";
  note("set");
  /(a)|(b)/.exec("b");
  note("unmatched group");
  /(1)(2)(3)(4)(5)(6)(7)(8)(9)(0)/.exec("x1234567890y");
  note("ten groups");
  for (const line of out) console.log(line);

  const { get, set, enumerable, configurable } = Object.getOwnPropertyDescriptor(RegExp, "$1")!;
  console.log(typeof get, typeof set, enumerable, configurable);
}
