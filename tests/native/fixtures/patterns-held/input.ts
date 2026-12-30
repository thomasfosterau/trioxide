// Regular expressions in constants, which need no object unless something sees it.
const ATTRIBUTE = /[&"<]/g;
const CONTENT = /[&<]/g;
const TOKEN = /\s*(?:(?<number>\d+)|([a-z]+)|([-+*/()]))/y;
const WORD = /[a-z]+/gi;
const EMPTY = /x*/g;
const ASTRAL = /./gu;
const POINT = /./g;
const INDICES = /(b)(c)?/dg;
const DATE = /^(\d{4})-(\d\d)-(\d\d)$/;
const DIGIT = /\d/;
const COMMA = /\s*,\s*/;
const PAIR = /(\w)=(\w)?/g;
const SPECIAL = /[&<>"']/g;
const SEEN = /a/g;
const SHARED = /o/g;
const PASSED = /l+/g;
const LATER = /q/g;
export const EXPORTED = /l/g;

function escape(value: unknown, isAttribute?: boolean): string {
  const text = String(value ?? "");
  const pattern = isAttribute ? ATTRIBUTE : CONTENT;
  pattern.lastIndex = 0;
  let escaped = "";
  let last = 0;
  while (pattern.test(text)) {
    const i = pattern.lastIndex - 1;
    const ch = text[i];
    escaped += text.substring(last, i) + (ch === "&" ? "&amp;" : ch === '"' ? "&quot;" : "&lt;");
    last = i + 1;
  }
  return escaped + text.substring(last);
}

function tokens(source: string): string[] {
  const found: string[] = [];
  TOKEN.lastIndex = 0;
  for (;;) {
    const start = TOKEN.lastIndex;
    const match = TOKEN.exec(source);
    if (!match) {
      found.push(`end ${start} ${TOKEN.lastIndex}`);
      return found;
    }
    found.push(match[1] ? "number" : match[2] ? "name" : "sign", match[0]);
  }
}

function words(source: string): string {
  let all = "";
  let match: RegExpExecArray | null;
  while ((match = WORD.exec(source)) !== null) {
    all += `${match[0]}@${match.index}-${WORD.lastIndex} `;
  }
  return all;
}

function odd(start: number): string {
  WORD.lastIndex = start;
  const before = WORD.lastIndex;
  const is = WORD.test("one two");
  return `${before} ${is} ${WORD.lastIndex}`;
}

function empties(source: string): number[] {
  const found: number[] = [];
  EMPTY.lastIndex = 0;
  let match;
  while ((match = EMPTY.exec(source))) {
    found.push(match.index);
    if (match[0] === "") EMPTY.lastIndex++;
    if (found.length > 10) break;
  }
  return found;
}

function points(source: string): string[] {
  const pattern = source.length > 3 ? ASTRAL : POINT;
  const found: string[] = [];
  pattern.lastIndex = 0;
  let match;
  while ((match = pattern.exec(source))) found.push(`${match[0].length}:${pattern.lastIndex}`);
  return found;
}

function nested(outer: string): string {
  let found = "";
  SHARED.lastIndex = 0;
  while (SHARED.test(outer)) {
    found += SHARED.lastIndex;
    if (found.length < 3) inner();
  }
  return found;
}

function inner(): void {
  // Goes on where the other loop is.
  SHARED.test("oooo");
}

function year(text: string): number {
  const match = text.match(DATE);
  return match ? Number(match[1]) : 0;
}

function parts(text: string): string[] {
  return text.split(COMMA);
}

function pairs(text: string): string {
  return text.replace(PAIR, (match, key: string, value: string | undefined, at: number) => `${key}:${value ?? "none"}(${match.length}@${at})`);
}

const NAMES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;" };

function named(text: string): string {
  return text.replace(SPECIAL, (it) => NAMES[it] ?? "?");
}

function sees(text: string): string {
  // The method sets `lastIndex` to 0.
  SEEN.lastIndex = 1;
  const at = SEEN.lastIndex;
  const replaced = text.replace(SEEN, "b");
  return `${at} ${replaced} ${SEEN.lastIndex}`;
}

function count(pattern: RegExp, text: string): number {
  return text.match(pattern)?.length ?? 0;
}

function onlyInside(text: string): string[] {
  const own = DIGIT;
  const has = () => own.test(text);
  return [String(has()), String(own.test("none")), String(own.lastIndex)];
}

function early(): string {
  try {
    return String(TOO_LATE.test("z"));
  } catch (error) {
    return (error as Error).name;
  }
}

function* positions(text: string): Generator<number> {
  LATER.lastIndex = 0;
  while (LATER.test(text)) yield LATER.lastIndex;
}

async function waits(text: string): Promise<number> {
  const pattern = text.length > 2 ? ATTRIBUTE : CONTENT;
  pattern.lastIndex = 0;
  let found = 0;
  while (pattern.test(text)) {
    await null;
    found += pattern.lastIndex;
  }
  return found;
}

export async function main(): Promise<void> {
  console.log(early());
  console.log(escape('a & "b" < c', true), escape('a & "b" < c'), escape(null), escape(12), escape("é & 日本 <"));
  console.log(tokens("12 + foo*(3-b) ?"), tokens(""), tokens("日本"));
  console.log(words("One two, three"), words(""));
  console.log([0, 1, 3, 7, 8, 1.5, -2, -0, NaN, Infinity].map(odd));
  console.log(empties("axxb"), points("a😀b"), points("😀"), nested("foo boo zoo"));
  INDICES.lastIndex = 1;
  console.log(INDICES.exec("abcb"), INDICES.exec("abcb"), INDICES.exec("abcb"), INDICES.lastIndex);
  TOKEN.lastIndex = 0;
  const token = TOKEN.exec(" 42");
  console.log(token, token?.groups?.number, token?.input);
  console.log(year("2024-05-06"), year("nothing"), DATE.test("2024-05-06"), DATE.exec("2024-1"));
  console.log(parts("a , b,c"), parts(""), pairs("a=b c= d=e"), pairs("none"), named(`<a href="x">&</a>`));
  console.log(sees("aba"), count(PASSED, "hello well"), count(EXPORTED, "hello"));
  console.log(onlyInside("a1"), DIGIT.lastIndex);
  // What it is given is converted first, which can move `lastIndex`.
  WORD.lastIndex = 0;
  const moves = { toString: () => { WORD.lastIndex = 4; return "one two"; } };
  console.log(WORD.test(moves as unknown as string), WORD.lastIndex);
  console.log(DIGIT.test(12 as unknown as string), DIGIT.test(undefined as unknown as string), DATE.test(null as unknown as string));
  console.log([...positions("aqqbq")], await waits("a&<b"), await waits("&"));
  console.log((WORD.lastIndex = 5) + 1, WORD.lastIndex);
  try {
    WORD.test(Symbol("x") as unknown as string);
  } catch (error) {
    console.log((error as Error).message, WORD.lastIndex);
  }
}

const TOO_LATE = /z/g;
