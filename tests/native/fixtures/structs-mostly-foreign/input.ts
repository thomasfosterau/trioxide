// A class that code mostly uses without knowing it gains nothing from being a struct, but one that
// other code mostly uses knowing it does.

class Loose {
  first = 0;
  second = 1;
  third = 2;
  fourth = 3;
  fifth = 4;
  sixth = 5;
  sum(): number {
    return this.first + this.sixth;
  }
}

class Known {
  count = 0;
  step(): this {
    this.count += 1;
    return this;
  }
}

function total(value: any): number {
  let total = 0;
  total += value.first * value.first + (value.first > 2 ? value.first : -value.first);
  total += value.second * value.second + (value.second > 2 ? value.second : -value.second);
  total += value.third * value.third + (value.third > 2 ? value.third : -value.third);
  total += value.fourth * value.fourth + (value.fourth > 2 ? value.fourth : -value.fourth);
  total += value.fifth * value.fifth + (value.fifth > 2 ? value.fifth : -value.fifth);
  total += value.sixth * value.sixth + (value.sixth > 2 ? value.sixth : -value.sixth);
  if (typeof value === 'object') value.first += 1;
  return total;
}

function seen(value: any): number {
  return value.count;
}

export function main() {
  const loose = new Loose();
  (globalThis as any).__LOOSE__ = loose;
  console.log(total((globalThis as any).__LOOSE__), total((globalThis as any).__LOOSE__), total('other'), loose.sum(), JSON.stringify(loose));
  const known = new Known();
  known.step().step();
  known.count *= 2;
  console.log(seen(known), known.step().count, known);
}
