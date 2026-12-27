// Assigning the `length` of lists.

class Item { constructor(public name: string, public next: Item | undefined) {} }

class Encoder {
  lines!: string[];
  waiting?: Item[];
  constructor(isReady: boolean) { if (isReady) this.reset(); }
  reset() { this.lines = []; this.waiting = []; }
  add(text: string) { this.lines.push(text); this.waiting!.push(new Item(text, undefined)); }
  flush() { const lines = this.lines; const text = lines.join(); lines.length = 0; this.waiting!.length = lines.length + 1; return text; }
}
const later = (value: number) => { console.log('evaluated', value); return value; };

export function main(): void {
  const encoder = new Encoder(true); encoder.add('a'); encoder.add('b');
  console.log(encoder.flush(), encoder.lines.length, encoder.waiting?.length, encoder.waiting?.[0]?.name);
  encoder.waiting!.length--; console.log(encoder.waiting!.length); encoder.lines.length += 2; console.log(encoder.lines.length);
  console.log(encoder.waiting!.length = later(3));
  const unready = new Encoder(false);
  for (const assign of [() => { unready.lines.length = later(1); }, () => { unready.waiting!.length = later(2); }, () => { unready.lines.length++; }]) {
    try { assign(); } catch (error) { console.log((error as Error).message); }
  }
  const numbers: number[] = [1, 2, 3, 4];
  numbers.length = 2; console.log(numbers.length, numbers.join('|'));
  numbers.length = 5; console.log(numbers.length, numbers.join('|'), 3 in numbers, numbers[4]);
  numbers[3] = 7; console.log(numbers.join('|'), 3 in numbers, 4 in numbers);
  numbers.length = 4; console.log(numbers.join('|')); numbers.push(9); console.log(numbers.join('|'));
  for (const bad of [-1, 1.5, NaN, 2 ** 32]) { try { numbers.length = bad; } catch (error) { console.log((error as Error).name, (error as Error).message); } }
  numbers.length = 3000; numbers.push(1); console.log(numbers.length, 2999 in numbers, numbers[3000]);
  numbers.length = 1; console.log(numbers.join('|'), numbers.length);
  const shared = numbers; console.log(shared.length = 0, numbers.length, numbers[0]);
  const queue: Item[] = [];
  let last: Item | undefined;
  for (let turn = 0; turn < 3; turn++) {
    for (let i = 0; i < 4; i++) { last = new Item(`${turn}.${i}`, last); queue.push(last); }
    let names = '';
    for (const it of queue) { names += it.name; if (it.name.endsWith('2')) queue.length = 0; }
    console.log(names, queue.length);
  }
  console.log(last?.name, last?.next?.name);
  const texts = ['a', 'b', 'c']; let i = 2; texts.length = --i; console.log(texts.join(), texts.length, i);
  const flags = [true, false]; flags.length = 1; console.log(flags.length, flags[0], flags[1]);
  const pair = ['x', 'y']; [pair.length] = [1]; console.log(pair.join());
  const less = [1, 2, 3]; less.length--; less.length -= 1; console.log(less.join());
}
