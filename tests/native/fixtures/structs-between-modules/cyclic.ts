import { early } from './cyclic-other.js';

export class Late {
  value = 3;
}

export function make() {
  return new Late();
}

export const seen = early;
