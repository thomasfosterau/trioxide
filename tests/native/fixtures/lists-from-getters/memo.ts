let compared = 0;

export function memo<T extends readonly unknown[], R>(
  getDeps: (force?: boolean) => [...T],
  fn: (...args: T) => R,
  opts: { key: string; onChange?: (result: R) => void } = { key: 'none' },
): (force?: boolean) => R {
  let deps: unknown[] = [];
  let result: R | undefined;
  return (force) => {
    const newDeps = getDeps(force);
    const changed =
      newDeps.length !== deps.length ||
      newDeps.some((dep, index: number) => (compared++, deps[index] !== dep));
    if (!changed) return result!;
    deps = newDeps;
    result = fn(...newDeps);
    opts.onChange?.(result);
    return result;
  };
}

/** The same with `every`, `Object.is` and a value before the others. */
export const remember = <T extends unknown[], R>(deps: () => [...T], fn: (count: number, ...args: T) => R) => {
  let last: unknown[] = [];
  let result: R;
  let count = 0;
  return (): R => {
    const next = deps();
    if (last.length === next.length && next.every((it, at) => Object.is(it, last[at]))) return result;
    last = next;
    return (result = fn(++count, ...next));
  };
};

export const comparisons = () => compared;
