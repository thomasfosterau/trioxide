export var isArray = Array.isArray;
const prototype = Object.prototype;
export const hasOwn = prototype.hasOwnProperty;
export const keys = Object.keys;
export let latest: (value: object) => string[] = Object.keys;
export function replaceLatest(): void {
  latest = (value) => [...Object.keys(value), "replaced"];
}
