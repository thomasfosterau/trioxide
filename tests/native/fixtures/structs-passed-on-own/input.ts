// Methods of the program itself that are called like those of arrays get the function itself.

type Listener = (value: number) => void;

class Hub {
  private listeners: Listener[] = [];

  forEach(listener: Listener): this {
    if (!this.listeners.includes(listener)) this.listeners.push(listener);
    return this;
  }

  send(value: number): number {
    for (const it of this.listeners) it(value);
    return this.listeners.length;
  }
}

class Box<T> {
  constructor(readonly value: T) {}

  map<U>(change: (value: T) => U): Box<U> {
    return new Box(change(this.value));
  }
}

function twice(hub: Hub, listener: Listener): number {
  hub.forEach(listener);
  hub.forEach(listener);
  return hub.send(2);
}

function changed<T, U>(box: Box<T>, change: (value: T) => U): U {
  const next = box.map(change);
  return next.value;
}

function mapped(numbers: number[], change: (value: number) => number): number[] {
  const all = numbers.map(change);
  return all;
}

export function main(): string[] {
  const out: string[] = [];
  out.push(String(twice(new Hub(), (value) => out.push(`got ${value}`))));
  out.push(String(changed(new Box(1), (...all: unknown[]) => all.length)));
  out.push(String(changed(new Box("a"), (it) => it + "b")));
  out.push(mapped([1, 2], (it) => it * 3).join());
  return out;
}
