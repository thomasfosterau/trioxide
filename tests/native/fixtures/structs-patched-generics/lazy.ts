export class Lazy<T> {
  static runs = 0;
  #value: T | undefined;
  #made = false;
  constructor(private readonly make: () => T) {}
  get(): T {
    if (!this.#made) {
      this.#value = this.make();
      this.#made = true;
      Lazy.runs++;
    }
    return this.#value!;
  }
}
export class Reg<T> {
  private items: Record<string, T> = {};
  count = 0;
  set(k: string, v: T) {
    this.items[k] = v;
    this.count++;
  }
  get(k: string): T | undefined {
    return this.items[k];
  }
}
export default class Own_<T> {
  constructor(readonly v: T) {}
  tag() {
    return typeof this.v;
  }
}
export { Own_ as Own };
export function first<T>(l: readonly T[]): T | undefined {
  return l[0];
}
export function make<T>(v: T) {
  return { get: () => v, v };
}
