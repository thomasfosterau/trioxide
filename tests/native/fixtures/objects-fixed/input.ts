// Objects that can't get more properties stay so, also when some of theirs are only made once
// something asks for them.

const add = (it: any): string => {
  try {
    it.added = 1;
  } catch (error) {
    return (error as Error).name;
  }
  return String(it.added);
};

export function main(): void {
  const kinds: [string, () => any][] = [
    ['object', () => ({ name: 'own' })],
    ['function', () => function named() {}],
    ['class', () => class Named {}],
    ['error', () => new TypeError('message')],
    ['array', () => [1, 2]],
    ['typed array', () => new Uint8Array(2)],
    ['map', () => new Map()],
    ['date', () => new Date(0)],
  ];
  for (const [kind, make] of kinds) {
    const fixed = make();
    Object.preventExtensions(fixed);
    const parts = [kind, Object.isExtensible(fixed), add(fixed)];
    // Reads what is made late, and then tries again.
    parts.push(typeof fixed.name, typeof fixed.length, typeof fixed.stack, typeof fixed.prototype);
    parts.push(Object.isExtensible(fixed), add(fixed), 'added' in fixed);
    const late = make();
    parts.push(typeof late.name, typeof late.stack, add(late));
    Object.preventExtensions(late);
    parts.push(add(late), delete late.added, add(late), Object.isExtensible(late));
    console.log(parts.join(' '));
  }
  // What inherits from one still can, and a prototype that changes is seen at once.
  const parent = Object.preventExtensions({ own: 1 });
  const child: any = Object.create(parent);
  const read = (): unknown[] => [child.own, child.other];
  console.log(read().join(), add(child));
  Object.setPrototypeOf(child, { other: 2 });
  console.log(read().join(), Object.getPrototypeOf(child) === parent);
  Object.setPrototypeOf(child, null);
  console.log(read().join(), Object.getPrototypeOf(child));
  try {
    Object.setPrototypeOf(parent, child);
  } catch (error) {
    console.log((error as Error).name);
  }
  // What few objects have.
  const weak = new WeakMap<object, number>([[parent, 3]]);
  console.log(weak.get(parent), weak.delete(parent), weak.has(parent), weak.has(child));
}
