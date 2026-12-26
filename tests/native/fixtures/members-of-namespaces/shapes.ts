export const area = (width: number, height: number) => width * height;
export function twice(value: unknown) {
  return [value, value];
}
export function own(this: any) {
  return typeof this + Object.keys(this).length;
}
export const owner = function (this: any, _: TemplateStringsArray) {
  return Object.keys(this).length;
};
const make = (n: number) => (x: number) => ({ n, x });
export const made = make(4);
export const tag = (parts: TemplateStringsArray, ...rest: unknown[]) =>
  parts.join("|") + rest.length;
export const limit = 5;
export let count = 0;
export const bump = () => ++count;
export function replaced(this: any): string {
  return "first";
}
export function replace() {
  // @ts-expect-error functions can be assigned
  replaced = function (this: any) {
    return typeof this;
  };
}
export class Point {
  constructor(public x: number) {}
  static origin() {
    return new Point(0);
  }
}
export default 7;
export { area as "the area" };
