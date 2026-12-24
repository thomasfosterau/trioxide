// Assigning a private method and reading a private setter throw.

class Guarded {
  #count = 0;
  #method(): number {
    return this.#count;
  }
  set #only(value: number) {
    this.#count = value;
  }
  static #shared(): number {
    return 1;
  }
  write(): void {
    (this as any).#method = 1;
  }
  read(): unknown {
    return this.#only;
  }
  static replace(): void {
    (Guarded as any).#shared = 1;
  }
  fine(): number {
    this.#only = 5;
    this.#count += 1;
    return this.#method() + Guarded.#shared();
  }
}

function attempt(run: () => unknown): string {
  try {
    run();
    return 'returned';
  } catch (error) {
    return (error as Error).name;
  }
}

export function main(): void {
  const guarded = new Guarded();
  console.log(
    attempt(() => guarded.write()),
    attempt(() => guarded.read()),
    attempt(() => Guarded.replace()),
    guarded.fine(),
  );
}
