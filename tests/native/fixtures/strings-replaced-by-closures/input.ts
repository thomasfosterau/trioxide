// Functions that `replace` calls for each match.
class Names {
  private readonly values = new Map<string, string>([
    ["name", "Ada"],
    ["city", "London"],
  ]);
  misses = 0;

  fill(template: string): string {
    return template.replace(/\{\{\s*(\w+)\s*\}\}/g, (whole, key: string) => {
      const value = this.values.get(key);
      if (value === undefined) {
        this.misses++;
        return whole;
      }
      return value;
    });
  }
}

const decode = (text: string): string =>
  text.replace(/(\d+)([a-z ])/g, (_, count: string, letter: string) => letter.repeat(Number(count)));

const camel = (text: string): string => text.replace(/[-_]+(.)?/g, (_, next?: string) => (next ? next.toUpperCase() : ""));

function positions(text: string): [string, number[], boolean] {
  const found: number[] = [];
  let isWhole = true;
  const out = text.replace(/a(b)?/g, (match, b: string | undefined, position: number, whole: string) => {
    found.push(position);
    isWhole &&= whole === text;
    return b === undefined ? `[${match}]` : `<${b}>`;
  });
  return [out, found, isWhole];
}

function escapeHtml(text: string): string {
  return text.replace(/[&<>"]/g, (character) => {
    switch (character) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      default:
        return "&quot;";
    }
  });
}

function nested(text: string, depth: number): string {
  return depth === 0 ? text : text.replace(/\(([^()]*)\)/, (_, inner: string) => nested(`${inner}!`, depth - 1));
}

function untyped(text: any) {
  return text.replace(/x/g, (match: any) => match + 1);
}

const attempt = (run: () => string): string => {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
};

export function main(): void {
  const names = new Names();
  console.log(names.fill("{{name}} from {{ city }}, {{country}} {{name}}"), names.misses);
  console.log(decode("3a2b1 4c"), camel("some-long_name-"), camel(""));
  console.log(positions("abcaab é a"), positions("ab→a"));
  console.log(escapeHtml('<a href="x">Q&A</a>'), nested("((a)b)", 2));

  // The text is found before anything is replaced, whatever the function changes.
  let text = "one two";
  console.log(text.replace(/\w+/g, (word) => (text = text.toUpperCase()) + word.length), text);

  // Other results are converted.
  console.log("a1b22".replace(/\d+/g, (digits): any => Number(digits) * 2));
  console.log("abc".replace(/b/, (): any => undefined), "abc".replace(/b/, (): any => ({ toString: () => "!" })));
  console.log("abc".replace(/[abc]/g, (letter): any => ({ a: 1, b: null })[letter]));

  // Functions that need objects, all arguments or names.
  console.log("ab".replace(/(a)(b)/, (...all) => all.join("|")));
  console.log(
    "ab".replace(/(a)(b)/, function () {
      return String(arguments.length);
    }),
  );
  console.log(
    "2024-05".replace(/(?<year>\d+)-(?<month>\d+)/, (...all) => {
      const { year, month } = all[all.length - 1] as { year: string; month: string };
      return `${month}/${year}`;
    }),
  );
  console.log("2024-05".replace(/(?<year>\d+)-(?<month>\d+)/, (_, year: string, month: string) => `${month}.${year}`));
  console.log("aXbX".replaceAll(/x/gi, (match, position: number) => `${match}${position}`));
  console.log(untyped("axbx"), attempt(() => untyped(1)));
  console.log(
    attempt(() =>
      "abc".replace(/b/, (letter) => {
        throw new RangeError(letter);
      }),
    ),
  );

  // Only some matches have these groups.
  const kinds: string[] = [];
  "a1 b c3".replace(/([a-z])(?:(\d)|( ))?/g, (_, letter: string, digit?: string, space?: string) => {
    kinds.push(`${letter}:${digit ?? "none"}:${space === undefined}`);
    return "";
  });
  console.log(kinds);

  // The same expression runs in its own function.
  const shout = (value: string, depth: number): string =>
    value.replace(/[aeiou]/g, (vowel) => (depth > 0 ? shout(vowel + vowel, depth - 1) : vowel.toUpperCase()));
  console.log(shout("banana", 2));
  for (const word of ["x-y", "é-ü", "→-a"]) {
    console.log(word.replace(/(.)-(.)/, (_, a: string, b: string) => `${b}${a}`));
  }
}
