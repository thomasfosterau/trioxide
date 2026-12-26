import { Level } from './input.js';

export function lowest(): number {
  return Level.low.rank;
}

export class Counter {
  declare static count: number;
  declare static make: () => Counter;
  declare static Kind: new () => object;
  declare id: number;

  constructor() {
    Counter.count++;
    this.id = Counter.count;
  }
}
Counter.count = 0;
Counter.make = function named() {
  return new Counter();
};
Counter.Kind = class {};
