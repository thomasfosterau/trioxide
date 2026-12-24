export let total = 0;

export function add(a: number, b: number): number {
  total++;
  return a + b;
}

export function isEven(value: number): boolean {
  return value % 2 === 0;
}

export function greet(name = 'nobody'): string {
  return `hello ${name}`;
}

export function optional(a: number, b?: string): string {
  return `${a} ${b} ${arguments.length > 2}`;
}

export function changing(): string {
  return 'before';
}

export function replaceChanging(): void {
  // @ts-expect-error Functions can be assigned in JavaScript.
  changing = () => 'after';
}

export function fail(reason: string): never {
  throw new TypeError(reason);
}
