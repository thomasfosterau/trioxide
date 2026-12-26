// The `stack` of an error starts with the name and message that it has when something first reads
// it.
const first = (error: Error): string => error.stack!.split('\n')[0]!;

// Using `new.target` as a value keeps these from being structs.
class Named extends Error {
  constructor(message: string) {
    super(message);
    const made = new.target;
    this.name = made.name;
  }
}

class Captured extends Error {
  constructor(message: string) {
    super(message);
    const made = new.target;
    this.name = made.name;
    Error.captureStackTrace(this, Captured);
    this.name = 'Later';
    this.message = 'later';
  }
}

export function main(): void {
  console.log(first(new Named('x')));
  const changed = new Named('x');
  changed.message = 'y';
  console.log(first(changed));
  changed.message = 'z';
  console.log(first(changed), changed.message);
  const renamed = new TypeError('x');
  renamed.name = 'Renamed';
  console.log(first(renamed), Object.getOwnPropertyNames(renamed).join());
  console.log(first(new Captured('x')));
  const again = new Error('x');
  again.name = 'One';
  Error.captureStackTrace(again);
  again.name = 'Two';
  console.log(first(again));
  const own = new Error('x');
  own.stack = 'mine';
  own.message = 'y';
  console.log(own.stack, 'stack' in own, Object.keys(own));
  const kept = new Error('x');
  delete kept.stack;
  console.log(kept.stack);
  const getter = new RangeError('x');
  Object.defineProperty(getter, 'name', { get: () => 'From a getter' });
  console.log(first(getter));
  const nameless = new Error('x');
  nameless.name = '';
  console.log(first(nameless), first(new Error()));
}
