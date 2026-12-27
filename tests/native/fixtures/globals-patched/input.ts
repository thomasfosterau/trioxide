/** A program that changes what these calls do. */
export function main(): void {
  const text: string = "12";
  const pattern = /1/;
  const { isInteger } = Number;
  console.log(Number(text), Number.isInteger(1.5), pattern.test(text));
  RegExp.prototype.exec = () => null;
  console.log(pattern.test(text), /2/.test(text));
  RegExp.prototype.test = () => true;
  console.log(pattern.test("x"), /2/.test("x"));
  Number.isInteger = () => true;
  Object.assign(globalThis, { parseFloat: () => 5 });
  console.log(Number.isInteger(1.5), isInteger(1.5), parseFloat(text));
  Number = ((value: unknown) => `N${String(value)}`) as unknown as NumberConstructor;
  console.log(Number(text));
}
