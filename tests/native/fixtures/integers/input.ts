interface Item {
  readonly name: string;
  weight: number;
}

/** Counters and indexes, which can be integers, and what must stay a Number with a fraction. */
export function main(): void {
  counting();
  past();
  zeros();
  dividing();
  heap();
  captured([3, 1, 2]);
  sparse();
  once();
  letters("héllo wörld");
  mixed([0.5, 1.5, 2.5], 7);
}

function counting(): void {
  let ups = 0;
  for (let i = 0; i < 5; i++) ups += i;
  let downs = "";
  for (let i = 5; i >= -2; i--) downs += `${i},`;
  let twos = 0;
  for (let i = 1; i < 100; i += 2) twos = i;
  let i = 3;
  const used = [i++, i, ++i, i--, --i, i];
  console.log(ups, downs, twos, used);
  console.log(i / 2, -i, i % 2, i ** 2, i << 3, ~i, i | 0, String(i), i.toFixed(1), `${i}`);
}

/** Past 2^53 not every integer is a Number. */
function past(): void {
  let count = Number.MAX_SAFE_INTEGER - 1;
  const seen = [];
  for (let step = 0; step < 5; step++) {
    count++;
    seen.push(count);
  }
  console.log(seen);
  let sum = Number.MAX_SAFE_INTEGER;
  for (let step = 0; step < 4; step++) sum += 3;
  console.log(sum, sum % 7, sum - 1, sum + 1 - sum);
  let low = Number.MIN_SAFE_INTEGER;
  low--;
  low--;
  low--;
  console.log(low);
  let power = 1;
  for (let step = 0; step < 1100; step++) power *= 2;
  let square = 3;
  for (let step = 0; step < 6; step++) square = square * square;
  console.log(power, square);
}

function zeros(): void {
  let zero = 0;
  for (let i = 0; i < 1; i++) zero = i;
  const products = [];
  for (let i = -1; i <= 1; i++) products.push(i * zero, -i, i % 1);
  console.log(products, Object.is(zero, 0), 1 / zero);
}

function dividing(): void {
  const found = [];
  for (let i = 0; i < 9; i += 3) {
    found.push(Math.floor(i / 2), Math.trunc(i / 4), Math.floor((i - 4) / 2), i / 2, (i - 1) >> 1);
  }
  for (let i = 0; i < 2; i++) found.push(Math.floor(5 / i), Math.floor(i / 0), 7 % i);
  console.log(found);
}

/** Moves up and down in a tree in a list. */
function heap(): void {
  const items: Item[] = [];
  const order = [5, 3, 8, 1, 9, 2, 7];
  for (const weight of order) {
    items.push({ name: `n${weight}`, weight });
    let at = items.length - 1;
    while (at > 0) {
      const parent = (at - 1) >> 1;
      if (items[parent]!.weight <= items[at]!.weight) break;
      const moved = items[parent]!;
      items[parent] = items[at]!;
      items[at] = moved;
      at = parent;
    }
  }
  let out = "";
  while (items.length > 0) {
    const top = items[0]!;
    const last = items.pop()!;
    if (items.length > 0) {
      items[0] = last;
      let at = 0;
      for (;;) {
        let child = 2 * at + 1;
        if (child >= items.length) break;
        if (child + 1 < items.length && items[child + 1]!.weight < items[child]!.weight) child++;
        if (items[at]!.weight <= items[child]!.weight) break;
        const moved = items[child]!;
        items[child] = items[at]!;
        items[at] = moved;
        at = child;
      }
    }
    out += top.name;
  }
  console.log(out);
}

function captured(numbers: number[]): void {
  let calls = 0;
  let outside = 0;
  const sorted = [...numbers].sort((a, b) => {
    calls++;
    return a - b;
  });
  for (let i = 0; i < 3; i++) {
    outside++;
    const next = () => i + outside;
    console.log(next());
  }
  console.log(sorted, calls > 0);
}

// What stands before `||`, `&&` and `??` runs once.
function once(): void {
  let calls = 0;
  const next = (): number => (++calls * 7) & 3;
  let total = 0;
  for (let i = 0; i < 5; i++) {
    total += next() || 5;
    total += next() && 9;
  }
  console.log(total, calls);
}

function sparse(): void {
  const list: number[] = [];
  let at = 2;
  list[at] = 1;
  at -= 4;
  console.log(list.length, list[at], list[at + 100], list[at + 2], at in list, at + 4 in list);
  let position = list.length;
  position *= 2;
  list[position] = 4;
  console.log(list, position === 6, position !== list.length - 1, position ? "yes" : "no");
}

function letters(text: string): void {
  let vowels = 0;
  let codes = 0;
  for (let i = 0; i < text.length; i++) {
    if ("aeiou".includes(text[i]!)) vowels++;
    codes = (codes * 31 + text.charCodeAt(i)) % 65_537;
  }
  console.log(vowels, codes, text[text.length - 1], text[text.length]);
}

function mixed(numbers: number[], limit: number): void {
  let total = 0;
  let count = 0;
  for (let i = 0; i < limit; i++) {
    total += numbers[i % numbers.length]!;
    count += i % 2 === 0 ? 1 : 0;
  }
  let best = -1;
  for (let i = 0; i < numbers.length; i++) if (numbers[i]! > 1) best = i;
  let half = 1;
  half += 0.5;
  console.log(total, count, best, half, total / count);
}
