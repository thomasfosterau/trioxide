// Strings that a program builds piece by piece, which the compiled program appends to in place.
interface Item { name: string; price: number; tags: string[] }

function escape(text: string): string {
  let out = '';
  let last = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code === 60 || code === 38) {
      out += text.slice(last, i) + (code === 60 ? '&lt;' : '&amp;');
      last = i + 1;
    }
  }
  return out + text.slice(last);
}

function render(items: Item[]): string {
  let html = '<ul>';
  for (const item of items) {
    html += `<li>${escape(item.name)} $${item.price.toFixed(2)}` + item.tags.map((tag) => '#' + tag).join(' ') + '</li>';
  }
  return html + '</ul>';
}

// What was copied before an append keeps its value.
function shared(piece: string): string[] {
  let text = 'start ';
  const seen: string[] = [];
  for (let i = 0; i < 6; i++) {
    const before = text;
    text += piece + i;
    seen.push(before);
    text += text.length > 40 ? '' : text;
  }
  seen.push(text);
  return seen;
}

// From short to long, and from one byte for each code unit to two.
function widened(pieces: string[]): string {
  let text = '';
  const lengths: number[] = [];
  for (const piece of pieces) {
    text += piece;
    text += '-' + piece.slice(1) + piece.slice(-2, -1);
    lengths.push(text.length, text.charCodeAt(text.length - 1));
  }
  return text + lengths.join();
}

function parts(text: string, positions: number[]): void {
  for (const start of positions) {
    for (const end of positions) {
      console.log(start, end, '[' + text.slice(start, end) + '|' + text.substring(start, end) + '|' + text.slice(start) + ']');
    }
  }
}

function fixed(numbers: number[], digits: number[]): void {
  for (const number of numbers) {
    let line = '';
    for (const count of digits) line += number.toFixed(count) + ' ';
    console.log(line);
  }
}

function refused(count: number): string {
  try {
    return (1.5).toFixed(count);
  } catch (error) {
    return (error as Error).name + ': ' + (error as Error).message;
  }
}

export function main(): void {
  const items: Item[] = [
    { name: 'Lamp <1> & "co"', price: 19.99, tags: ['new', 'light'] },
    { name: 'Tisch für 4 & mehr', price: 1.005, tags: [] },
    { name: '机 <2>', price: 1e21, tags: ['家具'] },
  ];
  console.log(render(items));
  console.log(render([]) === '<ul></ul>');
  for (const piece of ['ab', 'é', 'ж', '😀']) console.log(shared(piece));
  console.log(widened(['abc', 'a longer piece of text than fits', 'é', 'ünï', 'жзи', 'end', '😀']));
  parts('hello wörld', [0, 3, -4, 2.9, NaN, Infinity, -Infinity, -0.5]);
  parts('дом', [1, -1]);
  fixed([0, -0, 1.005, 0.5, 1.5, 2.5, -1.5, -0.0000001, 1.45, 8.345, 0.000001, 123.456, 1e20, 1e21, 2 ** 53, NaN, -Infinity], [0, 1, 2, 7, 20]);
  console.log(refused(-1), refused(101), refused(NaN), refused(100), refused(0.9));
}
