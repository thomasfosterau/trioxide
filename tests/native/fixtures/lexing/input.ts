type Kind = "number" | "name" | "text" | "symbol" | "end";

interface Token {
  kind: Kind;
  text: string;
  at: number;
}

const SPACE = /\s/;
const DIGITS = /^[0-9]+(?:\.[0-9]+)?$/;

class Lexer {
  private at = 0;
  constructor(private readonly source: string) {}

  private skip(): void {
    while (this.source[this.at] === " " || this.source[this.at] === "\n") this.at++;
  }

  next(): Token {
    this.skip();
    const start = this.at;
    if (start >= this.source.length) return { kind: "end", text: "", at: start };
    const first = this.source[this.at++]!;
    let kind: Kind = "symbol";
    if (first >= "0" && first <= "9") {
      kind = "number";
      while (/[0-9.]/.test(this.source[this.at] ?? "")) this.at++;
    } else if ("a" <= first && "z" >= first) {
      kind = "name";
      while ((this.source[this.at] ?? "") >= "a" && (this.source[this.at] ?? "") <= "z") this.at++;
    } else if (first === "'" || first === '"') {
      kind = "text";
      while (this.source[this.at] !== first && this.at < this.source.length) {
        if (this.source.charAt(this.at) === "\\") this.at++;
        this.at++;
      }
      this.at++;
    }
    return { kind, text: this.source.slice(start, this.at), at: start };
  }
}

/** Reads text one character at a time. */
export function main(): void {
  const lexer = new Lexer("let total = 12.5 * (rate + 3)\n 'it\\'s' \"ok\" é ☃ x");
  for (let token = lexer.next(); token.kind !== "end"; token = lexer.next()) {
    const value = token.kind === "number" ? Number(token.text) : token.text.length;
    console.log(token.kind, JSON.stringify(token.text), token.at, value);
  }
  compared("bé☃");
  tested(["12", "1.5", "x1", "", " ", "\t", "1."]);
}

function compared(text: string): void {
  // Past the end there is nothing, which compares with no string, and `""` comes before all.
  for (let i = -1; i <= text.length; i++) {
    const at = text[i];
    const or = text[i] ?? "";
    console.log(
      i,
      [text[i]! < "c", text[i]! <= "c", text[i]! > "c", text[i]! >= "c"].join(),
      [(text[i] ?? "") < "c", (text[i] ?? "") <= "", (text[i] ?? "") > "b", or >= "b"].join(),
      [at === "b", at !== "b", text[i] === "b", text[i] !== "b", or === "", or !== ""].join(),
      [text[i]! < "bc", text[i]! > "ab", text < "bé", text >= "bé☃", "bé☄" > text].join(),
    );
  }
  console.log(text[0.5], text[-0], text["1" as unknown as number], text[1e10]);
  console.log("'"[0] === "'", '"'[0] === '"', "\\"[0] === "\\", "\0"[0] === "\0");
}

function tested(texts: string[]): void {
  for (const text of texts) {
    console.log(JSON.stringify(text), DIGITS.test(text), SPACE.test(text), /X/i.test(text));
  }
  // A String that nothing else holds.
  for (const value of [[12], { toString: () => "x" }, null] as unknown[]) {
    console.log(DIGITS.test(String(value)), /x/.test(String(value) + "y"), /^n/.test(`${value}`));
  }
}
