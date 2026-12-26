// Methods of object literals that use `this`, called by untyped code on copies of the objects.

interface Counter {
  count: number;
  label: string;
  next: Counter | null;
  add(by: number): number;
  double(): number;
}

function counter(count: number, label: string): Counter {
  return {
    count,
    label,
    next: null,
    add(by) {
      this.count += by;
      if (this.next) this.next.add(by);
      return this.count;
    },
    double() {
      return this.add(this.count);
    },
  };
}

// Code that doesn't know what it gets.
function copy(value: any): any {
  return { ...Object(value) };
}
function extended(value: any): any {
  return { extra: true, ...Object(value) };
}

interface Timer {
  ticks: number;
  tick(): Timer;
}

function timer(): Timer {
  return {
    ticks: 0.5,
    tick() {
      this.ticks++;
      return this;
    },
  };
}

function describe(value: any): string {
  return JSON.stringify(value, (key, it) => (key === 'next' && it ? it.label : it));
}

export function main(): void {
  const first = counter(1, 'first');
  const second = counter(10, 'second');
  first.next = second;
  console.log(first.add(1), second.count);

  const copied = copy(first);
  console.log(copied.add(5), first.count, second.count, copied.count);
  copied.count = 100;
  console.log(copied.add(1), describe(copied), Object.keys(copied));
  console.log(copied.add(0.25), copied.double(), copied.next === Object(second), second.count);

  // The copy is what it was before, with what it had besides.
  const seen = new Map<any, string>();
  const other = extended(first);
  seen.set(other, 'other');
  other.late = 'late';
  console.log(other.add(1), seen.get(other), Object.keys(other), describe(other));
  other.next = null;
  delete other.late;
  console.log(Object.keys(other), 'late' in other, other.add(1));

  const wide = { ...copy(second), count: 1.5, note: 'wide' };
  console.log(wide.add(1), Object.keys(wide));

  // Not a copy, but it has the same properties.
  const method = (name: string) => extended(first)[name];
  const made: any = Object({
    count: 3,
    label: 'made'.repeat(2),
    next: null,
    add: method('add'),
    double: method('double'),
  });
  console.log(made.double(), made.label, made.count);

  const started = timer();
  started.tick().tick();
  const again = copy(started);
  console.log(again.tick() === again, again.ticks, started.ticks);

  let total = 0;
  for (let index = 0; index < 100; index++) {
    const it = copy(first);
    it.next = null;
    total += it.add(index);
  }
  console.log(total);

  const fixed = Object.freeze(copy(timer()));
  try {
    fixed.tick();
    console.log('no error');
  } catch (error) {
    console.log(error instanceof TypeError, fixed.ticks);
  }
}
