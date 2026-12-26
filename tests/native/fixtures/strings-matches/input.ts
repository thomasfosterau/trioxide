// What `exec`, `match` and `matchAll` find, where only its elements are used and where more is.

const EMAIL = /^([a-z0-9_.+-]+)@([a-z0-9-]+)\.([a-z]{2,})$/i;
const WORDS = /[a-z]+/g;
const PAIR = /(\w)(\d)?/y;

function email(text: string): string {
  const m = text.match(EMAIL);
  if (!m) return 'none';
  const [whole, name, host] = m;
  return `${name} at ${host} dot ${m[3]} ${whole.length} ${m.length}`;
}

function date(text: string): number {
  const m = /^(\d{4})-(\d{2})(?:-(\d{2}))?$/.exec(text);
  return m === null ? -1 : Number(m[1]) * 10000 + Number(m[2]) * 100 + (m[3] === undefined ? 0 : Number(m[3]));
}

function each(text: string): string {
  const pattern = /([a-z]+)(\d+)?/g;
  let out = '';
  let m: RegExpExecArray | null;
  while ((m = pattern.exec(text)) !== null) {
    out += `${m[1]}:${m[2] ?? 'none'}:${pattern.lastIndex};`;
    if (m[0] === 'stop') break;
  }
  return out + pattern.lastIndex;
}

function words(text: string): string {
  const all = text.match(WORDS) ?? [];
  return `${all.length} ${all.join('+')} ${(text.match(/\d/g) || ['no']).map((it) => it + it).join()} ${WORDS.lastIndex}`;
}

function sticky(text: string): string {
  PAIR.lastIndex = 0;
  const parts: string[] = [];
  for (let m = PAIR.exec(text); m; m = PAIR.exec(text)) parts.push(m[1] + (m[2] ? '#' : ''));
  return parts.join() + (text.match(/\w/gy)?.length ?? 'null');
}

/** These use what isn't an element. */
function whole(text: string): void {
  const m = /(?<first>b)(c)?/.exec(text);
  console.log(m);
  if (m) console.log(m.index, m.input, m.groups?.first, m[1]);
  const n = text.match(/(a)(x)?/);
  console.log(n, JSON.stringify(n));
}

function all(text: string): string {
  let out = '';
  for (const m of text.matchAll(/([a-z])(\d)?/g)) {
    if (m[1] === 'x') continue;
    out += m[0] + (m[2] ?? '-') + m.length;
    if (m[1] === 'z') break;
  }
  for (const [, letter] of text.matchAll(/([a-z])\d/g)) out += letter;
  for (const m of text.matchAll(/\d/g)) out += m.index;
  for (const text2 of [...text.matchAll(WORDS)].map((m) => m[0])) out += `(${text2})`;
  return out + Array.from(text.matchAll(/z/g), (m) => m[0].length).join() + WORDS.lastIndex;
}

function legacy(): string {
  /(\d)(\d)/.exec('a12');
  const first = RegExp.$1 + RegExp.$2;
  'b34'.match(/\d/g);
  return first + RegExp.lastMatch;
}

function missing(texts: string[]): string {
  try {
    return String(texts[5].match(/a/)?.length);
  } catch (error) {
    return (error as Error).message + (/undef(i)/.exec(texts[5])?.[1] ?? '');
  }
}

export function main(): void {
  for (const text of ['', 'a.b@example.com', 'A@b.CO', '2026-12-26', '2026-12', 'ab1 cd stop2 stop e9', 'x1y2z3a4', 'abc b', 'caxbc']) {
    console.log(email(text), date(text), each(text), words(text), sticky(text), all(text));
    whole(text);
  }
  console.log(legacy(), missing(['a']));
  const own = /o/;
  own.exec = () => ['mine'] as unknown as RegExpExecArray;
  console.log(own.exec('no')?.[0], 'no'.match(own)?.[0]);
}
