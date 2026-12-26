// `stack` is an accessor of `Error.prototype`, where Node 22 gives every error a property.
const first = (error: Error): string | undefined => error.stack?.split('\n')[0];

class Failure extends Error {
  code = 1;
}

function attempt(run: () => void): void {
  try {
    run();
    console.log('done');
  } catch (error) {
    console.log((error as Error).name);
  }
}

export function main(): void {
  const { get, set, enumerable, configurable } = Object.getOwnPropertyDescriptor(Error.prototype, 'stack')!;
  console.log(get?.name, set?.name, enumerable, configurable);
  console.log(get?.call({}), first(get?.call(new TypeError('own')) && new TypeError('own')));
  attempt(() => get?.call(1));

  const error = new Failure('x');
  console.log(Object.getOwnPropertyNames(error), 'stack' in error, first(error));
  error.stack = 'mine';
  console.log(Object.keys(error), error.stack);
  delete error.stack;
  console.log(first(error));

  // Only text can be a stack, and the prototype keeps its accessor.
  attempt(() => {
    (error as { stack: unknown }).stack = 1;
  });
  attempt(() => {
    Error.prototype.stack = 'shared';
  });

  // Other objects get a property from this.
  const plain: { stack?: string } = {};
  Error.captureStackTrace(plain);
  console.log(Object.getOwnPropertyNames(plain), typeof plain.stack);
}
