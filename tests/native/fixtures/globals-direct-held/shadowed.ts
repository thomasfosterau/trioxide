import { hasOwn, isArray } from "./held.js";

const Object = { prototype: { hasOwnProperty: () => "not this" }, keys: () => ["nor this"] };
const { keys } = Object;

/** Here `Object` is something else. */
export function shadowed(value: object): unknown[] {
  return [hasOwn.call(value, "a"), isArray(value), keys(), Object.prototype.hasOwnProperty()];
}
