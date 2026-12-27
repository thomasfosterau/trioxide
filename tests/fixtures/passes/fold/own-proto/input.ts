// `{ __proto__ }` makes a property, and `{ __proto__: value }` sets the prototype.
export function main(): string {
  const __proto__ = 2;
  const own = { __proto__ };
  const set = { __proto__: null };
  return `${Object.keys(own)} ${Object.keys(set).length} ${Object.getPrototypeOf(set)}`;
}
