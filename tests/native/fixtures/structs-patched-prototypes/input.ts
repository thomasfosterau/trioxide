// The parent of a class can change, and with it what `super(…)` constructs.
class One {
  base: number;
  constructor() {
    this.base = 1;
  }
}
class Two {
  base: number;
  constructor() {
    this.base = 2;
  }
}
class Own extends One {
  constructor() {
    super();
  }
}
class Implicit extends One {}

export function main(): void {
  console.log(new Own().base, new Implicit().base);
  Object.setPrototypeOf(Own, Two);
  Reflect.setPrototypeOf(Implicit, Two);
  console.log(new Own().base, new Implicit().base);
}
