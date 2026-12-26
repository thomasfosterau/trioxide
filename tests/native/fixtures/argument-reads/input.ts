// Uses of `arguments` that need no object for it, next to those that do.

function sum(_first?: number, _second?: number): number {
  let total = 0;
  for (let i = 0; i < arguments.length; i++) total += arguments[i];
  return total;
}

function other(this: unknown, ..._rest: unknown[]): unknown[] {
  return [typeof this, arguments[0], arguments["1"], arguments[-1], arguments[0.5], arguments[9], arguments["length"]];
}

function passes(this: unknown, target: (...all: any[]) => unknown, ..._rest: unknown[]): unknown {
  return target.apply(this, arguments as unknown as unknown[]);
}

function both(first: number): unknown[] {
  const before = arguments[0];
  first = 7;
  return [before, arguments[0], first, arguments.length];
}

function changes(_first: number): unknown[] {
  arguments[0] = "changed";
  return [arguments[0], arguments.length];
}

function inner(): unknown {
  const read = () => arguments[1];
  return [arguments[0], read()];
}

function own(this: { tag: string }): string {
  return this.tag + arguments[0];
}

const applies = { apply: (self: unknown, list: ArrayLike<unknown>) => [self, list.length, Array.isArray(list)] };

function appliesOther(..._all: unknown[]): unknown {
  return (applies as unknown as () => void).apply("self", arguments as unknown as []);
}

function appliesNothing(callee: any): unknown {
  try {
    return callee.apply(null, arguments);
  } catch (error) {
    return (error as Error).message;
  }
}

function* generator(..._all: string[]): Generator<string> {
  yield arguments[0];
  yield arguments[1];
}

const call = (target: unknown, ...values: unknown[]) => (target as (...all: unknown[]) => unknown)(...values);

export function main(): void {
  console.log(sum(), sum(1), sum(1, 2), call(sum, 1, 2, 3, 4));
  console.log(call(other, "a", "b"), call(other));
  console.log(passes(Math.max as never, 3, 9), passes(other as never, 1));
  console.log(both(1), changes(1), call(inner, 1, 2));
  console.log(own.call({ tag: "own " }, ...(["x"] as unknown as [])));
  console.log(appliesOther(1, 2), appliesNothing(undefined), appliesNothing({ apply: 1 }), appliesNothing({}));
  console.log([...generator("p", "q")]);
  (Object.prototype as any)[9] = "inherited";
  console.log(call(other, "a")
  );
  delete (Object.prototype as any)[9];
}
