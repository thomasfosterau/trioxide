// `new.target` in the constructors of classes that can be structs is the class of the instance.
class AppError extends Error {
  constructor(message: string, readonly code: number) {
    super(message);
    this.name = new.target.name;
  }
}
class NotFound extends AppError {
  constructor(readonly what: string) {
    super(`${what} not found`, 404);
  }
}
class Prefixed extends Error {
  readonly at: number;
  constructor(message: string, at = 1) {
    super(`${new.target.name}: ${message}`);
    Object.setPrototypeOf(this, new.target.prototype);
    Error.captureStackTrace(this, new.target);
    this.at = at;
  }
}
class Deeper extends Prefixed {}
class Tagged {
  readonly tag: string;
  constructor(readonly n: number) {
    this.tag = new.target.name;
  }
}
class More extends Tagged {}
class Named extends Error {
  override name = new.target === undefined ? 'field' : 'never';
}
// These use more of it than the name.
abstract class Shape {
  constructor(readonly size: number) {
    if (new.target === Shape) throw new TypeError('abstract');
  }
}
class Square extends Shape {}
class Lazy {
  readonly name: () => string;
  constructor() {
    this.name = () => new.target.name;
  }
}
class Counted {
  static made = 0;
  readonly made: number;
  constructor() {
    this.made = ++new.target.made;
  }
  target(): unknown {
    return new.target;
  }
}
const kind = function (this: unknown): string {
  return new.target ? `new ${new.target.name}` : 'called';
};
function Old(this: any): void {
  if (!new.target) throw new AppError('without new', 0);
  this.made = new.target.name;
}
function check(run: () => void): void {
  try {
    run();
  } catch (error) {
    if (error instanceof AppError) console.log(error.name, error.message, error.code, error instanceof NotFound && error.what);
    else if (error instanceof Prefixed) console.log(error.name, error.message, error.at, error instanceof Deeper);
    else if (error instanceof Tagged) console.log(error.tag, error.n);
    else console.log(String(error));
    if (error instanceof Error) console.log(error.stack!.split('\n')[0], `${error}`);
  }
}
export function main(): void {
  for (const n of [1, 2, 3, 4, 5, 6, 7]) {
    check(() => {
      if (n === 1) throw new AppError('a', 1);
      if (n === 2) throw new NotFound('b');
      if (n === 3) throw new Prefixed('c');
      if (n === 4) throw new Deeper('d', 4);
      if (n === 5) throw new Tagged(5);
      if (n === 6) throw new More(6);
      throw new Named('x');
    });
  }
  console.log(new Square(3).size, new Lazy().name());
  console.log(new Counted().made, new Counted().made, new Counted().target());
  console.log(kind(), new (Old as any)().made);
  check(() => (Old as any)());
  check(() => {
    new (Shape as any)(1);
  });
}
