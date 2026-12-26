/** What this has is only called once the class below is there. */
export namespace Result {
  export function make(value: number): Box {
    return new Box(value);
  }

  export function both(a: number, b: number): Box[] {
    return [make(a), new Box(b)];
  }
}

function twice(value: number): Box {
  return new Box(value * 2);
}

const makers = {
  once: (value: number) => new Ok(value),
};

const others = { twice };

const steps = [(value: number) => new Ok(value + 1).value, (value: number) => new Ok(value * 3).value];

class Ok {
  static readonly of = (value: number): Ok => new Ok(value);
  constructor(public value: number) {}
  map(change: (value: number) => number): Ok {
    return Ok.of(change(this.value));
  }
}

class Box {
  constructor(public value: number) {}
}

function early(): string {
  try {
    return String(new Later(1).value);
  } catch (error) {
    return (error as Error).message;
  }
}

function run(call: () => string): string {
  return call();
}

// These do run before their class is there.
const direct = early();
const passed = run(() => {
  try {
    return String(new Later(2).value);
  } catch (error) {
    return (error as Error).message;
  }
});

class Later {
  constructor(public value: number) {}
}

export function main(): void {
  console.log(Result.make(1).value, Result.both(2, 3).map((it) => it.value).join());
  console.log(makers.once(4).value, makers.once(5).map((it) => it + 1).value, others.twice(5).value);
  console.log(steps.map((step) => step(10)).join());
  console.log(direct, passed, early());
}
