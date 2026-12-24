// node:punycode (RFC 3492), which Node keeps for old programs.

const LARGEST = 2 ** 31 - 1;
const BASE = 36;
const LEAST = 1;
const MOST = 26;
const INITIAL_BIAS = 72;
const INITIAL_CODE = 0x80;
const DIGITS = 'abcdefghijklmnopqrstuvwxyz0123456789';

const failures = {
  overflow: 'Overflow: input needs wider integers to process',
  'not-basic': 'Illegal input >= 0x80 (not a basic code point)',
  'invalid-input': 'Invalid input',
};
const fail = (kind) => new RangeError(failures[kind]);

function adapt(delta, count, isFirst) {
  let rest = Math.floor(delta / (isFirst ? 700 : 2));
  rest += Math.floor(rest / count);
  let bias = 0;
  while (rest > ((BASE - LEAST) * MOST) / 2) {
    rest = Math.floor(rest / (BASE - LEAST));
    bias += BASE;
  }
  return Math.floor(bias + ((BASE - LEAST + 1) * rest) / (rest + 38));
}

const threshold = (position, bias) => Math.min(Math.max(position - bias, LEAST), MOST);

const ucs2 = {
  decode: (text) => Array.from(text, (character) => character.codePointAt(0)),
  encode: (points) => String.fromCodePoint(...points),
};

function decode(input) {
  const end = Math.max(input.lastIndexOf('-'), 0);
  const output = [];
  for (const character of input.slice(0, end)) {
    if (character.charCodeAt(0) >= 0x80) throw fail('not-basic');
    output.push(character.charCodeAt(0));
  }
  let code = INITIAL_CODE;
  let bias = INITIAL_BIAS;
  let index = 0;
  for (let at = end > 0 ? end + 1 : 0; at < input.length; ) {
    const before = index;
    for (let weight = 1, position = BASE; ; position += BASE) {
      if (at >= input.length) throw fail('invalid-input');
      const digit = DIGITS.indexOf(input[at].toLowerCase());
      at += 1;
      if (digit === -1) throw fail('invalid-input');
      if (digit > Math.floor((LARGEST - index) / weight)) throw fail('overflow');
      index += digit * weight;
      const least = threshold(position, bias);
      if (digit < least) break;
      if (weight > Math.floor(LARGEST / (BASE - least))) throw fail('overflow');
      weight *= BASE - least;
    }
    const count = output.length + 1;
    bias = adapt(index - before, count, before === 0);
    code += Math.floor(index / count);
    if (code > LARGEST) throw fail('overflow');
    index %= count;
    output.splice(index, 0, code);
    index += 1;
  }
  return String.fromCodePoint(...output);
}

function encode(input) {
  const points = ucs2.decode(input);
  const basic = points.filter((point) => point < 0x80);
  let output = String.fromCharCode(...basic);
  if (basic.length > 0) output += '-';
  let handled = basic.length;
  let code = INITIAL_CODE;
  let delta = 0;
  let bias = INITIAL_BIAS;
  while (handled < points.length) {
    const next = Math.min(...points.filter((point) => point >= code));
    if (next - code > Math.floor((LARGEST - delta) / (handled + 1))) throw fail('overflow');
    delta += (next - code) * (handled + 1);
    code = next;
    for (const point of points) {
      if (point < code) delta += 1;
      if (delta > LARGEST) throw fail('overflow');
      if (point !== code) continue;
      let rest = delta;
      for (let position = BASE; ; position += BASE) {
        const least = threshold(position, bias);
        if (rest < least) break;
        output += DIGITS[least + ((rest - least) % (BASE - least))];
        rest = Math.floor((rest - least) / (BASE - least));
      }
      output += DIGITS[rest];
      bias = adapt(delta, handled + 1, handled === basic.length);
      delta = 0;
      handled += 1;
    }
    delta += 1;
    code += 1;
  }
  return output;
}

/** Converts each label of a domain, and leaves what is before the `@` of an address alone. */
function mapDomain(text, convert) {
  const parts = text.split('@');
  const [start, domain] = parts.length > 1 ? [`${parts[0]}@`, parts[1]] : ['', text];
  const labels = domain.replace(/[\u3002\uff0e\uff61]/g, '.').split('.');
  return start + labels.map(convert).join('.');
}

const toUnicode = (text) =>
  mapDomain(text, (label) => (label.startsWith('xn--') ? decode(label.slice(4).toLowerCase()) : label));
const toASCII = (text) =>
  mapDomain(text, (label) => (/[^\0-\x7f]/.test(label) ? `xn--${encode(label)}` : label));

const version = '2.1.0';
export { decode, encode, toASCII, toUnicode, ucs2, version };
export default { version, ucs2, decode, encode, toASCII, toUnicode };
