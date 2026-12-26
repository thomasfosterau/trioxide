function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
}

function quoted(key: string): string {
  return /^[_$a-zA-Z][_$a-zA-Z0-9]*$/.test(key) ? key : JSON.stringify(key);
}

/** `value` is anything, so this has to look at what it is. */
function shown(value: any): unknown {
  return value.replace(/^(-)?0\./, "$1.");
}

function first(text: string | undefined): string {
  return text!.replace(/[aeiou]/, "_");
}

const replacer = {
  replace(pattern: RegExp, by: string): string {
    return `${pattern.source} by ${by}, ${pattern.lastIndex}`;
  },
};

/** Tests and replaces with literals, which need no object. */
export function main(): void {
  console.log(quoted("name"), quoted("two words"), quoted(""), quoted("$"));
  console.log(shown("0.5"), shown("-0.25"), shown("10.5"), shown(String(0.125)));
  console.log(shown(replacer), attempt(() => shown(undefined)));
  console.log(first("hello"), first("xyz"), attempt(() => first(undefined)));

  const text = "The quick brown fox, the lazy dog";
  console.log(text.replace(/the/gi, "a"), text.replaceAll(/o/g, "$&$&"));
  console.log(text.replace(/(?<first>\w+) (\w+)/, "$2 $<first> $$ $' $` $3"));
  console.log(text.replace(/(\w)(\w*)/g, (_, head: string, rest: string) => head.toUpperCase() + rest));
  console.log(text.replace(/q(u)(x)?/, (...parts) => JSON.stringify(parts)));
  console.log(text.replace(/x*/g, "-"), "héé".replace(/é/g, "ê"), "😀a".replace(/./gu, "<$&>"));
  console.log(text.replace(/fox/, 5 as unknown as string), text.replace(/fox/, undefined!));
  console.log(attempt(() => text.replaceAll(/o/, "0")), text.replace(/T/y, "t"));

  // The function runs the same expression again.
  const nested = (value: string, depth: number): string =>
    value.replace(/\((.*)\)/, (_, inside: string) => (depth > 0 ? `[${nested(inside, depth - 1)}]` : inside));
  console.log(nested("a(b(c(d)))", 2));

  // `test` turns what it gets into a String.
  const values: unknown[] = [undefined, null, 12, true, ["ab"], { toString: () => "ab" }];
  console.log(values.map((value) => /^(undefined|null|12|true|ab)$/.test(value as string)));
  console.log(attempt(() => /a/.test(Symbol("a") as unknown as string)));
  console.log(values.map((value) => String(value)), String(Symbol("a")), String(10n));
  console.log(attempt(() => String(Object.create(null))));

  let order = "";
  const late = (): string => ((order += "late"), "!");
  console.log(attempt(() => (null as unknown as string).replace(/a/, late())), order);

  // `RegExp.$1` asks for what matched last, whichever way.
  console.log("a1b2".replace(/([a-z])(\d)/g, "$2$1"), RegExp.$1, RegExp.$2, RegExp.lastMatch);
  console.log(/(c)/.test("abc"), RegExp.$1);
  console.log("xyz".replace(/(y)/, (_, y: string) => y + RegExp.$1));
}
