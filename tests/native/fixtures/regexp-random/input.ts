// Regular expressions made from random numbers, matched in short texts.

const ATOMS = ['a', 'b', 'A', '.', '[ab]', '[^a]', '\\w', '\\W', '\\s', 'ab', '^', '$', '\\b', '\\B', '\u0436', '[\u0430-\u044f]', '\u00e9', '\\1'];
const REPEATS = ['*', '+', '?', '*?', '+?', '??', '{2}', '{1,2}', '{0,2}?', '{2,}', '', ''];
const TEXTS = ['', 'a', 'ab', 'ba', 'aab', 'abab', 'bAab', ' a b', 'aabbaa', 'b\nab', '_a-b A', '\u0416ab\u0436', 'a\u00c9b', 's\u017fk\u212a'];
const FLAGS = ['', 'i', 'm', 's', 'g', 'y', 'im', 'gi', 'u', 'gu'];

let state = 42;

function random(below: number): number {
  state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
  return (state >>> 12) % below;
}

function pattern(depth: number): string {
  let out = '';
  for (let count = random(3) + 1; count > 0; count--) {
    const kind = random(ATOMS.length + (depth > 0 ? 9 : 0));
    if (kind < ATOMS.length) {
      const atom = ATOMS[kind];
      out += atom;
      if (!['^', '$', '\\b', '\\B', 'ab'].includes(atom)) out += REPEATS[random(REPEATS.length)];
      continue;
    }
    let inside = pattern(depth - 1);
    if (random(3) === 0) inside += '|' + pattern(depth - 1);
    const start = ['(?:', '(?:', '(', '(', '(', '(?=', '(?!'][random(7)];
    out += start + inside + ')';
    if (start !== '(?=' && start !== '(?!') out += REPEATS[random(REPEATS.length)];
  }
  return out;
}

/** What comes out of `count` patterns, as a number for each hundred of them. */
export function sweep(count: number, show: boolean): void {
  let hash = 0;
  for (let index = 1; index <= count; index++) {
    let source = pattern(2);
    const flags = FLAGS[random(FLAGS.length)];
    // `\\1` without a group means something else.
    if (!/\((?!\?)/.test(source)) source = source.replaceAll('\\1', '(b)\\1');
    const regexp = new RegExp(source, flags);
    let results = '';
    for (const text of TEXTS) {
      // Another engine matches these.
      if (flags.includes('u') && /[^\0-\xff]/.test(text)) continue;
      regexp.lastIndex = 0;
      for (let round = 0; round < 2; round++) {
        const found = regexp.exec(text);
        results += found === null ? 'null' : `${found.index}${JSON.stringify(found)}`;
        results += regexp.lastIndex;
      }
      results += text.replace(regexp, '<$1>') + '\n';
    }
    if (show) console.log(index, source, flags, JSON.stringify(results));
    for (let at = 0; at < results.length; at++) hash = (Math.imul(hash, 31) + results.charCodeAt(at)) | 0;
    if (index % 100 === 0) console.log(index, hash, source, flags);
  }
}

export function main(): void {
  sweep(2000, false);
}
