// A module whose `JSON` isn't the global one.

const JSON = { parse: (...values: unknown[]): unknown => values.length };

export function own(text: string): unknown {
  const value = JSON.parse(text) as { a: number };
  return value;
}
