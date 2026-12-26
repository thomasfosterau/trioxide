// Classes that extend `Error`, and what their instances are where the program knows the class and
// where it doesn't.

const print = (...values: unknown[]): void => console.log(...values);

class ParseError extends Error {
  readonly line: number;

  constructor(message: string, line: number) {
    super(message);
    this.name = 'ParseError';
    this.line = line;
  }

  where(): string {
    return `line ${this.line}: ${this.message}`;
  }
}

class HttpError extends Error {
  override name = 'HttpError';

  constructor(
    readonly status: number,
    message?: string,
    options?: ErrorOptions,
  ) {
    super(message ?? `status ${status}`, options);
  }

  get isClient(): boolean {
    return this.status < 500;
  }
}

class AppError extends Error {
  constructor(
    message: string,
    readonly code: string,
  ) {
    super(message);
    this.name = new.target.name;
  }
}

class BaseError extends Error {
  constructor(
    message: string,
    readonly code: string,
  ) {
    super(message);
    this.name = 'BaseError';
    Object.setPrototypeOf(this, BaseError.prototype);
    Error.captureStackTrace(this, BaseError);
  }

  describe(): string {
    return `[${this.code}] ${this.message}`;
  }
}

class NotFound extends BaseError {
  constructor(readonly path: string) {
    super(`no ${path}`, 'NOT_FOUND');
    this.name = 'NotFound';
    Object.setPrototypeOf(this, NotFound.prototype);
  }

  override describe(): string {
    return `${super.describe()} at ${this.path}`;
  }
}

class Denied extends BaseError {
  readonly by: { user: string };

  constructor(user: string) {
    super('denied', 'DENIED');
    Object.setPrototypeOf(this, Denied.prototype);
    this.by = { user };
  }
}

// Without a constructor.
class Plain extends Error {}
class Wrong extends TypeError {}
class TooFar extends RangeError {
  limit = 10;
}
class Deeper extends Plain {
  depth = 2;
}

// One that some engines have.
class Captured extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'Captured';
    if (Error.captureStackTrace) {
      Error.captureStackTrace(this, this.constructor);
    }
  }
}

class Silent extends Error {
  constructor(readonly reason: string) {
    super();
  }
}

class Assigned extends Error {
  constructor(message: string) {
    super();
    this.message = message;
  }
}

class Caused extends Error {
  constructor(
    message: string,
    override readonly cause: unknown,
  ) {
    super(message);
  }
}

class Resource {
  constructor(public name: string) {}
}

class Busy extends Error {
  constructor(readonly resource: Resource) {
    super(`${resource.name} is busy`);
  }
}

function firstLine(error: unknown): string {
  return (error as Error).stack!.split('\n')[0]!;
}

/** What code that only knows `Error` finds. */
function shown(error: unknown): string {
  if (!(error instanceof Error)) return `no error: ${String(error)}`;
  const own = Object.keys(error).join();
  return `${error.name}|${error.message}|${String(error)}|${firstLine(error)}|${own}|${JSON.stringify(error)}`;
}

/** What code that knows the classes does. */
function known(error: unknown): string {
  if (error instanceof ParseError) return error.where();
  if (error instanceof HttpError) return `${error.name} ${error.status} ${error.isClient} ${error.message}`;
  if (error instanceof NotFound) return `not found: ${error.path} ${error.describe()} ${error.name}`;
  if (error instanceof Denied) return `denied: ${error.by.user} ${error.describe()} ${error.name}`;
  if (error instanceof BaseError) return `base: ${error.describe()}`;
  if (error instanceof Deeper) return `deeper: ${error.depth} ${error.message}`;
  if (error instanceof Plain) return `plain: ${error.message}`;
  if (error instanceof TooFar) return `too far: ${error.limit} ${error.message}`;
  if (error instanceof Wrong) return `wrong: ${error.message}`;
  if (error instanceof Silent) return `silent: ${error.reason} "${error.message}"`;
  if (error instanceof Assigned) return `assigned: ${error.message}`;
  if (error instanceof Captured) return `captured: ${error.message}`;
  if (error instanceof Caused) return `caused: ${error.message} by ${known(error.cause)}`;
  if (error instanceof Busy) return `busy: ${error.resource.name}`;
  if (error instanceof TypeError) return `a TypeError: ${error.message}`;
  if (error instanceof Error) return `an Error: ${error.message}`;
  return `something else: ${String(error)}`;
}

function caught(run: () => unknown): void {
  try {
    run();
    print('nothing');
  } catch (error) {
    print(known(error));
    print(shown(error));
  }
}

function raise(which: number, nothing: { inner?: { value: number } }): number {
  switch (which) {
    case 0:
      throw new ParseError('unexpected end', 3);
    case 1:
      throw new HttpError(404);
    case 2:
      throw new HttpError(503, 'later');
    case 3:
      throw new NotFound('/tmp/a');
    case 4:
      throw new Denied('someone');
    case 5:
      throw new BaseError('base', 'BASE');
    case 6:
      throw new Plain('plain');
    case 7:
      throw new Plain();
    case 8:
      throw new Wrong('wrong type');
    case 9:
      throw new TooFar('far');
    case 10:
      throw new Deeper('deep');
    case 11:
      throw new Captured('captured');
    case 12:
      throw new Silent('because');
    case 13:
      throw new Assigned('later');
    case 14:
      throw new Caused('outer', new ParseError('inner', 1));
    case 15:
      throw new Busy(new Resource('disk'));
    case 16:
      return nothing.inner!.value;
    case 17:
      throw 'a text';
    case 18:
      throw new AppError('app', 'E_APP');
    default:
      return which;
  }
}

function changes(): void {
  const error = new ParseError('first', 1);
  error.message = `context: ${error.message}`;
  print(error.where(), firstLine(error), String(error));
  try {
    throw error;
  } catch (thrown) {
    print(thrown === error);
    if (thrown instanceof ParseError) {
      thrown.message += '!';
      print(thrown === error, error.message, shown(thrown));
    }
  }
}

function causes(): void {
  const inner = new HttpError(500, 'inner');
  const outer = new HttpError(502, 'outer', { cause: inner });
  print(outer.cause === inner, known(outer.cause));
  const plain = new Plain('with', { cause: 5 });
  print(plain.cause, 'cause' in plain, 'cause' in inner, 'message' in new Plain());
  print(Object.prototype.hasOwnProperty.call(plain, 'message'));
  // Node 22 also has `stack` among them.
  const names = (error: object) => Object.getOwnPropertyNames(error).filter((name) => name !== 'stack');
  print(names(outer).join(), names(new Silent('x')).join());
  // The runtime makes these.
  const both = new AggregateError([inner, plain], 'both');
  print(both.errors.map(known).join('; '));
}

function printed(): void {
  const line = (error: Error): Error => {
    // Only its first line is the same everywhere.
    error.stack = firstLine(error);
    return error;
  };
  console.log(line(new ParseError('printed', 4)));
  console.log(line(new HttpError(400, 'printed', { cause: 'x' })));
  console.log(line(new NotFound('b')), [line(new Plain('in a list'))]);
  console.log('%s and %o', 'text', 5, line(new Deeper('d')).message);
}

// Code that knows nothing of the class changes the message, which the instance has too.
function retitled(): void {
  const change = (error: any): void => {
    error.message = `changed ${error.message}`;
  };
  const errors: unknown[] = [new ParseError('one', 1), new Plain(), new Error('other')];
  for (const error of errors) {
    try {
      throw error;
    } catch (thrown) {
      change(thrown);
      print(known(thrown), shown(thrown));
    }
  }
  const error = new ParseError('two', 2);
  change(error);
  error.message += '!';
  print(error.where(), JSON.stringify(error), { ...error });
}

// An interface that errors and other classes have in common.
interface Coded {
  readonly code: string;
}

class CodedError extends Error implements Coded {
  constructor(
    message: string,
    readonly code: string,
  ) {
    super(message);
  }
}

class Status implements Coded {
  constructor(readonly code: string) {}
}

function coded(): void {
  const all: Coded[] = [new CodedError('m', 'E_A'), new Status('S')];
  for (const it of all) print(it.code, it instanceof CodedError ? it.message : 'no message', it instanceof Error);
  try {
    throw all[1];
  } catch (error) {
    print(error instanceof Error, error instanceof Status && error.code, error);
  }
}

// One with a method that the language calls, which stays an object.
class Shown extends Error {
  override toString(): string {
    return `shown ${this.message}`;
  }
}

function special(): void {
  try {
    throw new Shown('here');
  } catch (error) {
    print(`${error}`, error instanceof Shown && error.message, String(error));
  }
}

async function load(which: number): Promise<number> {
  await null;
  return raise(which, {});
}

async function rejections(): Promise<void> {
  for (const which of [0, 3, 14, 16, 17]) {
    try {
      print(await load(which));
    } catch (error) {
      print(known(error));
    }
  }
  const all = await Promise.allSettled([load(1), load(4), load(100)]);
  print(all.map((it) => (it.status === 'fulfilled' ? `${it.value}` : known(it.reason))).join('; '));
  await load(2).catch((error: unknown) => print(known(error)));
  await Promise.reject(new Plain('rejected')).then(null, (error: unknown) => print(known(error)));
}

function kept(): void {
  const errors: ParseError[] = [];
  for (let i = 0; i < 3; i++) errors.push(new ParseError(`e${i}`, i));
  const last: Error | undefined = errors.at(-1);
  print(errors.map((it) => it.where()).join(), last?.message);
  const copy = structuredClone(new Plain('cloned'));
  print(copy instanceof Error, copy.message, copy.name);
}

export async function main(): Promise<void> {
  for (let which = 0; which < 20; which++) caught(() => raise(which, {}));
  changes();
  causes();
  printed();
  retitled();
  coded();
  special();
  kept();
  await rejections();
}
