import { describe } from "./utils.js";

// The helper means the global.
class String {
  constructor(readonly value: unknown) {}
}

export function size(value: string): string {
  return `${describe(value)} ${new String(value).value}`;
}
