// How strings are kept: parts of long ones, strings that grow, and code units of one or two bytes.

/** Tells strings with the same code units apart from all others. */
function sum(text: string): number {
  let sum = text.length;
  for (let index = 0; index < text.length; index++) sum = (sum * 31 + text.charCodeAt(index)) | 0;
  return sum;
}

function parts(fill: string): void {
  let text = `ab${fill.repeat(300)}cd`;
  const part = text.slice(1, -1);
  const inner = part.substring(1, 280);
  text += '!';
  text += text;
  let grown = inner;
  for (let index = 0; index < 5; index++) grown += part.slice(index, 200 + index);
  console.log(sum(text), sum(part), sum(inner), sum(grown), grown.startsWith(inner));
  const names = new Map([[part, 'part'], [inner, 'inner']]);
  console.log(names.get(`b${fill.repeat(300)}c`), names.get(fill.repeat(279)), names.get(fill));
}

function widths(): void {
  const wide = `${'x'.repeat(150)}\u0416${'y'.repeat(150)}`;
  const left = wide.slice(0, 150);
  const right = wide.slice(151);
  console.log(left === 'x'.repeat(150), right === 'y'.repeat(150), left < wide, wide > left);
  console.log(new Set([left, 'x'.repeat(150), wide, `${left}\u0416${right}`]).size);
  let text = 'narrow';
  text += '\u00e9';
  text += '\ud83d';
  text += '\ude00';
  text += 'narrow';
  console.log(text, text.length, text.slice(0, 7), text.indexOf('\ude00'), text.lastIndexOf('n'));
  console.log(wide.replace('\u0416', '-').length, left.includes('\u0416'), wide.replaceAll('x', '').length);
}

function searches(): void {
  const text = 'abcabcab'.repeat(60);
  const wide = `${text}\u0416${text}`;
  for (const it of [text, wide]) {
    for (const search of ['', 'a', 'ab', 'bca', 'cabab', 'z', 'abz', '\u0416', '\u0416a', 'b\u0416']) {
      console.log(
        search,
        it.indexOf(search), it.indexOf(search, 7), it.indexOf(search, 400), it.indexOf(search, 5000),
        it.lastIndexOf(search), it.lastIndexOf(search, 7), it.lastIndexOf(search, 400), it.lastIndexOf(search, -1),
        it.split(search).length,
      );
    }
  }
}

function letters(): void {
  for (const text of ['', 'abc', 'ABC', 'Straße', '\u00c0\u00d7\u00de\u00df', '\u00b5\u00ff\u00f7', 'ΑΣ ΣΑΣ', 'ЁЖ ёж', '\u0130I', '\ud801\udc00\ud801', '漢字Ab']) {
    console.log(text.toLowerCase(), text.toUpperCase(), text.toLowerCase().length, text.toUpperCase().length);
  }
  for (const text of ['  a b ', '\u00a0\u0416\u3000', '\ufeff', '\u2028x', 'x\t\n']) {
    console.log(JSON.stringify([text.trim(), text.trimStart(), text.trimEnd()]));
  }
}

function numbers(): void {
  const texts = ['0', '-0', '-', '.', '1.', '.5', '-.5', '007', '1.5.2', '12px', '0x1F', '1e3', ' 42 ', '+7', '123456789012345', '1234567890123456',
    '0.1', '0.000001', '9007199254740993', '1.7976931348623157e308', '-12.375', '99999.99999', '\u0661', 'Infinity', '1_000', ''];
  for (const text of texts) {
    console.log(JSON.stringify(text), Number(text), parseFloat(text), parseInt(text), parseInt(text, 10), parseInt(text, 16), parseInt(text, 2));
  }
  let text = '';
  for (const number of [0, 5, 9, 10, 42, 99, 100, 101, 999, 1000, 10203, 4294967295, 4294967296, -1, -0, 0.5, 1e21]) text += `${number} `;
  console.log(text);
}

export function main(): void {
  parts('x');
  parts('\u0416');
  parts('é');
  widths();
  searches();
  letters();
  numbers();
}
