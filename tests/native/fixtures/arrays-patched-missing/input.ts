// Elements on the prototypes, which reading an element that an array doesn't have finds.
const unknown = (value: unknown): any => value;
const at = (array: any, index: any): unknown => array[index];

export function main(): void {
  const list = unknown(["own", ,]);
  const read = (): unknown[] => [at(list, 0), at(list, 1), at(list, 2), at([], 0)];
  const visit = (): unknown => list.map((value: unknown) => value);
  // Printing would find these elements too.
  const notes: unknown[][] = [];
  const note = (): unknown => Object.defineProperty(notes, notes.length, { value: [read(), visit()] });
  note();

  unknown(Object.prototype)[1] = "of objects";
  note();
  delete unknown(Object.prototype)[1];
  note();

  unknown(Array.prototype)[1] = "of arrays";
  note();
  Object.defineProperty(Array.prototype, 2, {
    configurable: true,
    get(this: unknown[]) {
      return `asked by ${this === list ? "the list" : "another"}`;
    },
  });
  note();
  delete unknown(Array.prototype)[2];
  unknown(Array.prototype).length = 0;
  note();
  for (const [read, visited] of notes) console.log(read, visited);
}
