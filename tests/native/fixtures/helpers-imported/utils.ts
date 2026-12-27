let calls = 0;

export function last<T>(list: readonly T[]): T | undefined {
  return list[list.length - 1];
}

export const first = <T>(list: readonly T[]): T | undefined => list[0];
export const twice = (n: number) => { const more = n * 2; return more; };
export const pair = (a: unknown, b: unknown) => ({ a, b });

// These use something of this module, or can be told apart, so they stay here.
export function counted(value: string): string {
  calls++;
  return `${value} ${calls}`;
}
export const callsSoFar = (): number => calls;
export function parts(strings: TemplateStringsArray): TemplateStringsArray {
  return strings;
}
export function template(): TemplateStringsArray {
  return parts`same`;
}
export function given(this: unknown): string {
  return typeof this;
}

function orElse(value: unknown, other = "none", ...rest: unknown[]): unknown {
  return value ?? (rest.length > 0 ? rest : other);
}
export { orElse as or, orElse as default };

export let changing = (): string => "before";
export function change(): void {
  changing = () => "after";
}

export function describe(value: unknown): string {
  return Array.isArray(value) ? `list of ${value.length}` : String(value);
}

export function depth(value: unknown): number {
  return Array.isArray(value) ? 1 + depth(value[0]) : 0;
}

export function digits(n: number, base = digits.length): string {
  return n < 10 ? `${n}` : digits(Math.floor(n / 10), base) + (n % 10);
}

function kind(value: string): "text";
function kind(value: number): "number";
function kind(value: unknown): string {
  return typeof value === "string" ? "text" : "number";
}
export { kind };
