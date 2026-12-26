// Generators in `for…of`, spread and destructuring, whose results have no objects unless
// something could see them.

function* numbers(): Generator<number> {
  yield 1;
  yield 2;
  yield 3;
}

function* throws(): Generator<number> {
  yield 1;
  throw new Error("thrown");
}

const results = {
  [Symbol.iterator]() {
    let count = 0;
    return {
      next() {
        count++;
        return {
          get done() {
            console.log("done", count);
            return count > 2;
          },
          get value() {
            console.log("value", count);
            return count;
          },
        };
      },
    };
  },
};

function* delegates(): Generator<number, void, unknown> {
  yield 0;
  yield* results;
}

let itself: Generator<number>;
function* nested(): Generator<number> {
  yield 1;
  for (const value of itself) yield value;
}

function message(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).message;
  }
}

export function main(): void {
  for (const value of delegates()) console.log(value);
  console.log(message(() => [...throws()]));

  itself = nested();
  console.log(message(() => [...itself]));
  console.log([...itself]);

  const started = numbers();
  started.next();
  console.log([...started], [...started]);
  const [first] = started;
  console.log(first);

  const own = numbers();
  const { next } = own;
  own.next = function (...args) {
    console.log("own next", args.length);
    return next.apply(this, args);
  };
  console.log([...own]);

  // An iterator keeps the `next` that it had.
  const kept = numbers();
  for (const value of kept) {
    console.log(value);
    kept.next = () => {
      throw new Error("not called");
    };
  }

  // Every generator function has a prototype of its own, which has nothing.
  const generators = Object.getPrototypeOf(Object.getPrototypeOf(numbers()));
  console.log(Object.hasOwn(generators, "next"), Reflect.ownKeys(Object.getPrototypeOf(numbers())));
  console.log(numbers(), Object.prototype.toString.call(numbers()));
  const original = generators.next;
  generators.next = function (value: unknown) {
    const result = original.call(this, value);
    return result.done ? result : { value: result.value * 10, done: false };
  };
  console.log([...numbers()], Math.max(...numbers()));
  generators.next = original;
  console.log([...numbers()]);
}
