// A decorated class: its elements are collected, then their decorators are applied.
const logged = (value: any, _: any): any => value;

@logged
export class Counter {
  @logged count = 0;
  @logged accessor step = 1;
  @logged increment() {
    this.count += this.step;
  }
  @logged static #instances = 0;
  static create() {
    Counter.#instances++;
    return new Counter();
  }
}
