export class Vector {
  constructor(
    readonly x: number,
    readonly y: number,
  ) {}
}

const { sqrt } = Math;
let made = 0;

export const vector = (x: number, y = x): Vector => {
  made++;
  return new Vector(x, y);
};

export const add = function (a: Vector, b: Vector): Vector {
  return vector(a.x + b.x, a.y + b.y);
};

const size = (it: Vector) => sqrt(it.x ** 2 + it.y ** 2);
const count = () => made;
export { count, size as length };

export const depth = (n: number): number => (n === 0 ? 0 : 1 + depth(n - 1));

// Used as a value by another module.
export const scale = (it: Vector) => vector(it.x * 2, it.y * 2);

// Called before it is there, so its variable has to be checked.
export const problems: string[] = [];
const tryEarly = () => {
  try {
    problems.push(String(early(1)));
  } catch (error) {
    problems.push(String(error));
  }
};
tryEarly();
export const early = (n: number) => n + 1;
tryEarly();

export const later = async (it: Promise<number>) => vector(await it).x;
export const total = (...all: number[]) => all.reduce((a, b) => a + b, 0);

// Assigned again.
export let changing = (n: number) => n + 1;
export const change = () => {
  changing = (n) => n * 100;
};
