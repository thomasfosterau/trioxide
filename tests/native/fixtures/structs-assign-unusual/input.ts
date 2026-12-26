// What `Object.assign` does that assigning fields doesn't: these stay objects.

// What is given as `undefined` is assigned, unlike what isn't given.
type Loose = { left?: number; right?: number };

class Pair {
  left: number | undefined = 1;
  right: number | undefined = 2;
  update(options: Loose): this {
    Object.assign(this, options);
    return this;
  }
}

// A setter runs.
class Guarded {
  #level = 0;
  set level(value: number) {
    this.#level = Math.min(value, 10);
  }
  get level(): number {
    return this.#level;
  }
  constructor(options: { level: number }) {
    Object.assign(this, options);
  }
}

// It gets a property that isn't declared.
class Open {
  known = 1;
  constructor(options: { known: number; extra: string }) {
    Object.assign(this, options);
  }
}

class Copied {
  label = "none";
  count = 1;
  copy(source: Copied): void {
    Object.assign(this, source);
  }
}

class Fixed {
  size = 1;
}

export function main(): void {
  const pair = new Pair();
  pair.update({ left: 3 });
  console.log(pair.left, pair.right);
  pair.update({ right: undefined });
  console.log(pair.left, pair.right);

  console.log(new Guarded({ level: 40 }).level);
  console.log(Object.keys(new Open({ known: 2, extra: "more" })).join());

  const one = new Copied();
  const other = new Copied();
  other.label = "other";
  one.copy(other);
  console.log(one.label, one.count);

  const point = { x: 1, y: 2 };
  console.log(Object.assign(point, { x: 9, y: 9 }) === point, point.x);

  // It returns its target, takes several sources, and throws for those that can't change.
  const made = Object.assign(new Fixed(), { size: 2 }, { size: 3 });
  console.log(made.size, made instanceof Fixed);
  const frozen = Object.freeze({ size: 1 });
  try {
    Object.assign(frozen, { size: 2 });
  } catch (error) {
    console.log((error as Error).name, frozen.size);
  }
  let missing: Fixed | undefined;
  if (one.count === 2) missing = new Fixed();
  try {
    Object.assign(missing!, { size: 2 });
  } catch (error) {
    console.log((error as Error).message);
  }
}
