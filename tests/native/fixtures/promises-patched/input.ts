// `Promise.all` calls what the program replaced.

export async function main(): Promise<void> {
  const log: string[] = [];

  const own = Promise.resolve(1);
  own.then = function (this: Promise<number>, ...args: Parameters<typeof own.then>) {
    log.push("own then");
    return Promise.prototype.then.apply(this, args);
  } as typeof own.then;
  console.log(await Promise.all([own, 2]), log.splice(0));

  class Later<T> extends Promise<T> {}
  const all = Later.all([Later.resolve(1), Promise.resolve(2)]);
  console.log(all instanceof Later, await all);

  const { resolve } = Promise;
  Promise.resolve = function (this: PromiseConstructor, value?: unknown) {
    log.push(`resolve ${typeof value}`);
    return resolve.call(this, value);
  } as typeof Promise.resolve;
  console.log(await Promise.all([1, "a"]), log.splice(0));
  Promise.resolve = resolve;

  const { then } = Promise.prototype;
  Promise.prototype.then = function (this: Promise<unknown>, ...args: unknown[]) {
    log.push("then");
    return Reflect.apply(then, this, args);
  } as typeof then;
  const both = Promise.all([Promise.resolve(3), 4]);
  Promise.prototype.then = then;
  console.log(await both, log.splice(0));
}
