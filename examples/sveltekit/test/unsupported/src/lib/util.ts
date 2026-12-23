export let changing = 0;

export function rest(...values: number[]): number {
  return values.length;
}

export async function later(): Promise<void> {}

export function fine(value: string): string {
  return value + "!";
}
