function kind(value: unknown): string {
  return Object.prototype.toString.call(value).slice(8, -1);
}

function inspect(list: any): void {
  console.log(kind({}), kind([]), list["1"], Object.hasOwn(list, 1), list.pop(), list.length);
}

/** The same after a program changed what objects and arrays inherit. */
export function main(): void {
  inspect([1, 2]);
  const objects: any = Object.prototype;
  const arrays: any = Array.prototype;

  arrays[1] = "inherited";
  inspect([1, , 3]);
  delete arrays[1];

  arrays[Symbol.toStringTag] = "List";
  inspect([1, 2]);
  delete arrays[Symbol.toStringTag];

  objects[Symbol.toStringTag] = "Thing";
  inspect([1, 2]);
  delete objects[Symbol.toStringTag];

  const { pop } = arrays;
  arrays.pop = function () {
    return `popped ${pop.call(this)}`;
  };
  inspect([1, 2]);
  arrays.pop = pop;

  const { toString } = objects;
  objects.toString = () => "[object Other]";
  inspect([1, 2]);
  objects.toString = toString;
  inspect([1, 2]);
}
