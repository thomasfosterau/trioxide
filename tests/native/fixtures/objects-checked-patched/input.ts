// The same questions, asked of a program that replaces the functions that answer them.
function check(value: any): string {
  const is = Object.prototype.toString.call(value) === '[object Object]';
  return `${Object.keys(value).length} ${is} ${value.hasOwnProperty('a')}`;
}

export function main(): void {
  const { hasOwnProperty, toString } = Object.prototype;
  const { keys } = Object;
  const value = { a: 1, b: 2 };
  console.log(check(value), check([1]), check(Object.prototype));
  Object.prototype.hasOwnProperty = function (name) {
    return hasOwnProperty.call(this, `${String(name)}!`);
  };
  console.log(check(value), check({ 'a!': 1 }));
  Object.prototype.toString = () => '[object Object]';
  console.log(check(value), check([1]));
  Object.keys = (it: object) => [...keys(it), 'more'];
  console.log(check(value), check([1]));
  Object.keys = keys;
  Object.prototype.toString = toString;
  Object.prototype.hasOwnProperty = hasOwnProperty;
  console.log(check(value), check([1]));
  Object.defineProperty(Object.prototype, Symbol.toStringTag, { value: 'Any', configurable: true });
  console.log(check(value), check([1]));
  delete (Object.prototype as any)[Symbol.toStringTag];
  console.log(check(value), check([1]));
}
