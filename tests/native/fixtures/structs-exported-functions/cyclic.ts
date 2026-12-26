import { odd } from './cyclic-other.js';

export const even = (n: number): boolean => n === 0 || odd(n - 1);
export { first } from './cyclic-other.js';
