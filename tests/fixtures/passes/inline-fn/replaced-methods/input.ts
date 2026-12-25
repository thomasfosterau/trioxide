// Methods that the program replaces on an instance, which only a cast allows.

class Counter {
  value(): number {
    return 1;
  }

  twice(): number {
    return this.value() * 2;
  }
}

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log((error as Error).name);
  }
}

export function main(): void {
  const kept = new Counter();
  console.log(kept.value());
  const replaced = new Counter();
  (replaced as unknown as { value: unknown }).value = 3;
  attempt(() => replaced.value());
  attempt(() => {
    replaced.value();
    return "called";
  });
  attempt(() => replaced.twice());
}
