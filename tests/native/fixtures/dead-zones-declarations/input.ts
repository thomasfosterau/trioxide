// Functions that use variables declared below them, run before and after those are initialised.

function attempt(run: () => unknown): void {
  try {
    console.log('returned', run());
  } catch (error) {
    console.log(String(error));
  }
}

// Only declarations between the use and the class: nothing can run too early.
class First {
  second = new Second(1);
  third(): Third {
    return new Third();
  }
}
const make = () => new Second(limit);
function hoisted(): number {
  return new Second(limit).value;
}
class Second {
  constructor(readonly value: number) {}
}
const limit = 5;
export class Third extends Second {
  constructor() {
    super(limit);
  }
}
console.log(new First().second.value, new First().third().value, make().value, hoisted());

// Something runs in between.
const early = () => new Late().value;
class Before {
  read(): number {
    return new Late().value;
  }
}
attempt(early);
attempt(() => new Before().read());
class Late {
  value = 1;
}
attempt(early);
attempt(() => new Before().read());

// A class whose declaration runs code.
const later = () => new Later().value;
class Runs {
  static result = (() => {
    attempt(later);
    return 1;
  })();
}
class Later {
  value = Runs.result;
}
attempt(later);

const key = () => new Keyed().value;
class Computed {
  [(attempt(key), 'name')](): void {}
}
class Keyed {
  value = 3;
}
attempt(key);

// In a function the order counts as before.
class Inner {
  run(): void {
    const use = () => value;
    attempt(use);
    const value = 4;
    attempt(use);
  }
}

export function main(): void {
  new Inner().run();
  console.log(new Computed() instanceof Computed, Runs.result);
}
