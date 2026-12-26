// Numbers from elements of lists of strings, and back in other radixes.

const TEXTS = ['12', ' 7 ', '0x1f', '1e3', '', 'z', '-0', '3.75abc', '9007199254740993', 'Infinity'];

function converted(texts: string[]): void {
  for (let index = 0; index <= texts.length; index++) {
    const text = texts[index];
    console.log(Number(text), parseInt(text), parseInt(text, 10), parseInt(texts[index], 36), parseFloat(text), +text);
  }
}

function radixes(value: number): string {
  return [
    value.toString(), value.toString(2), value.toString(8), value.toString(16), value.toString(36),
    (value * 3).toString(16).padStart(6, '0'), (value + 1).toString(10),
  ].join(' ');
}

function smallest(values: number[], other: number): number {
  return Math.min(values[0], values[1], other) + Math.max(values[2], values[9] ?? 1, other);
}

export function main(): void {
  for (const digits of ['9007199254740993', 'zzzzzzzzzzzzzzzzzzzz', '1234567890abcdefghijklmnopqrstuvwxyz', '121020102012011111111111112222222222222000000000000001']) {
    let line = '';
    for (let radix = 2; radix <= 36; radix++) line += parseInt(digits, radix) + ' ';
    console.log(line);
  }
  converted(TEXTS);
  for (const value of [0, -0, 1, 255, -255, 35, 36, 2 ** 53, 2 ** 53 + 2, -(2 ** 60), 1e21, 0.5, -3.14, 1e-7, NaN, -Infinity]) {
    console.log(radixes(value));
  }
  console.log(smallest([3, 2, 1], 5), smallest([], 5), smallest([-0, 0, 7], 0));
  try {
    console.log((5).toString(37));
  } catch (error) {
    console.log(String(error));
  }
}
