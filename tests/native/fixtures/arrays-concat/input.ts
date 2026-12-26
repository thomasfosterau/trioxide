// `concat` with objects that say themselves whether they are spread.
function attempt(name: string, run: () => unknown): void {
  try {
    console.log(name, run());
  } catch (error) {
    console.log(name, (error as Error).name);
  }
}

export function main(): void {
  const like: Record<PropertyKey, unknown> = { 0: 'a', 2: 'c', length: 3 };
  attempt('as a whole', () => [1].concat(like as never));
  like[Symbol.isConcatSpreadable] = true;
  attempt('spread', () => [1].concat(like as never));
  const whole = Object.assign([2, 3], { [Symbol.isConcatSpreadable]: false });
  attempt('an array as a whole', () => [1].concat(whole as never).length);

  // One that is too long is noticed before its elements are read.
  like.length = Number.MAX_SAFE_INTEGER;
  attempt('too long', () => [1].concat(like as never));
  const proxy = new Proxy([], { get: (_, key) => (key === 'length' ? Number.MAX_SAFE_INTEGER : undefined) });
  attempt('a proxy', () => [].concat(1 as never, proxy));

  // Nothing uses the result, but the object is still read.
  const log: string[] = [];
  const watched = {
    get [Symbol.isConcatSpreadable]() {
      log.push('read');
      return false;
    },
  };
  [1].concat(watched as never);
  try {
    [1].concat(like as never);
    log.push('no error');
  } catch (error) {
    log.push((error as Error).name);
  }
  console.log(log);
}
