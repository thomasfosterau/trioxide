// A module of its own, whose functions others call directly.
let calls = 0;

export class Random {
  private seed: number;

  constructor(seed: number) {
    this.seed = seed % 2147483647;
  }

  next(limit: number): number {
    calls++;
    this.seed = (this.seed * 48271) % 2147483647;
    return this.seed % limit;
  }

  /** The product is larger than 2^53, so it is rounded. */
  coarse(): number {
    this.seed = (this.seed * 1103515245 + 12345) % 2147483648;
    return this.seed;
  }
}

export function calledSoFar(): number {
  return calls;
}

export function clampIndex(index: number, length: number): number {
  if (index < 0) return 0;
  return index >= length ? length - 1 : index;
}
