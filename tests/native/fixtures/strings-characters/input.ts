// Loops over the characters of strings, `charAt` and `String.fromCharCode`.

const TEXTS = ['', 'abc', 'a\ud83d\ude00b', '\ud800', '\ud800\ud800\udc00\udc00', 'é\u0416z', '\ude00x\ud83d'];

function characters(text: string): string {
  let out = '';
  for (const c of text) out += `${c.length}${c}|`;
  return out;
}

function early(text: string, stop: string): string {
  const seen: string[] = [];
  outer: for (let c of text) {
    if (c === stop) break;
    for (const other of text) {
      if (other === c) continue outer;
      if (other > c) break;
    }
    c += '!';
    seen.push(c);
  }
  return seen.join();
}

/** The loop goes on with the string that it started with. */
function reassigned(text: string): number {
  let count = 0;
  for (const c of text) {
    text += c;
    count++;
  }
  return count * 1000 + text.length;
}

function closures(text: string): string {
  const all: (() => string)[] = [];
  for (const c of text) all.push(() => c + c);
  return all.map((it) => it()).join('-');
}

async function awaited(text: string): Promise<string> {
  let out = '';
  for (const c of text) out = (await Promise.resolve(c)) + out;
  return out;
}

function* yielded(text: string): Generator<string> {
  for (const c of text) yield c.toUpperCase();
}

function codes(text: string): string {
  let out = '';
  for (let index = -1; index <= text.length; index++) {
    const c = text.charAt(index);
    if (c === '') out += '_';
    else if (c >= 'a' && c < 'z') out += String.fromCharCode(c.charCodeAt(0) + 1);
    else out += `(${text.charCodeAt(index).toString(16)})`;
    if (c < 'b') out += '<';
  }
  return out;
}

function made(): void {
  for (const code of [0x41, 0xe9, 0x416, 0xd83d, 65536 + 66, -1, 67.9, NaN, Infinity, -65469]) {
    const c = String.fromCharCode(code);
    console.log(c.length, c.charCodeAt(0), c === 'A', c < 'C', c.toLowerCase().charCodeAt(0));
  }
  console.log(String.fromCharCode(), String.fromCharCode(72, 105), String.fromCharCode(0xd83d, 0xde00));
  let text = '';
  for (let index = 0; index < 60; index++) text = String.fromCharCode(97 + (index % 26)) + text;
  console.log(text);
}

function ordered(): void {
  const words = ['b', 'A', 'a', 'B', 'ab', 'aB', 'Ab', 'a b', 'a-b', '_', '10', '9', '', 'é', 'e', 'f', 'E', 'z\u0000', 'z', 'Z'];
  console.log(JSON.stringify(words.sort((a, b) => a.localeCompare(b))));
  console.log('resume'.localeCompare('résumé'), 'a'.localeCompare('a'), 'co-op'.localeCompare('coop'));
}

function points(text: string): string {
  let out = '';
  for (let index = -1; index <= text.length; index++) out += text.codePointAt(index) + ' ';
  return out;
}

function attempt(run: () => string): string {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
}

function escaped(): void {
  const texts = [...TEXTS, 'a b&c=%d/é?;:@+$,#', "-_.!~*'()", '\u007f\u0080\u07ff\u0800\uffff'];
  for (const text of texts) {
    console.log(attempt(() => encodeURIComponent(text)), attempt(() => encodeURI(text)));
    console.log(attempt(() => decodeURIComponent(encodeURIComponent(text)) === text ? 'same' : 'other'));
  }
  for (const text of ['%', '%4', '%41', '%zz', '%e9', '%C3%A9', '%C3%', '%C3x', '%F0%9F%98%80', '%c0%80', '%ED%A0%80', '%2F%23%41+', 'é%41', 'ж%2f%D0%B6', '%FF', '%80', '%+4', '%F8%80%80%80%80']) {
    console.log(attempt(() => decodeURIComponent(text)), attempt(() => decodeURI(text)));
  }
}

export async function main(): Promise<void> {
  escaped();
  for (const text of TEXTS) console.log(points(text));
  for (const text of TEXTS) {
    console.log(characters(text), early(text, 'b'), reassigned(text), closures(text), codes(text));
    console.log(await awaited(text), [...yielded(text)].join());
  }
  made();
  ordered();
}
