import { seen } from './circle.js';

export function read() {
  return LIMIT;
}

export function shape() {
  return { size: () => LIMIT };
}

var LIMIT = 10;
export const both = () => [...seen, read(), shape().size()].join();
