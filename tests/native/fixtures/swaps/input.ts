interface Named {
  name: string;
}

/** Arrays that are only read, which need no heap. */
function literals(a: number, b: Named): string {
  const seen: unknown[] = [];
  for (const child of [2 * a + 1, 2 * a + 2]) seen.push(child);
  for (const named of [b, null, b]) seen.push(named?.name);
  const table = ["x", "y", "z"];
  const at = (index: number) => table[index];
  const sizes = [a, a * 2];
  for (let i = -1; i <= sizes.length; i++) seen.push(sizes[i], table[i]);
  const calls = [() => a, () => b.name];
  const changed = [1, 2];
  changed[0]++;
  const kept = [a, b.name];
  return `${seen.join()} ${at(1)} ${calls[0]()} ${changed} ${kept}`;
}

/** Lists of a given length, whatever that is. */
function filled(length: number): string {
  const squares = Array.from({ length }, (_, i) => i * i);
  const rows = Array.from({ length }, () => Array.from({ length: 2 }, (_, i) => `${i}`));
  rows[0]?.push("own");
  return `${squares.length} ${squares.join()} ${rows.map((it) => it.join("")).join()}`;
}

function lists(): void {
  for (const length of [3, 0, -1, 2.7, NaN]) console.log(filled(length));
  for (const length of [Infinity, 2 ** 32]) {
    try {
      filled(length);
    } catch (error) {
      console.log(String(error));
    }
  }
  // The first argument is always undefined, unless the object has elements too.
  console.log(Array.from({ length: 2 }, (it) => it), Array.from({ length: 2, 0: "a" }, (it) => it));
  console.log(Array.from({ length: "2" as unknown as number }, (_, i) => i));
}

/** Swaps, which need no array, unless the program changes what makes one iterable. */
export function main(): void {
  const list: Named[] = [{ name: "a" }, { name: "b" }, { name: "c" }];
  [list[0], list[2]] = [list[2]!, list[0]!];
  console.log(list.map((it) => it.name).join());

  console.log(literals(3, list[1]!));

  let first = 1;
  let second = "2";
  let third = 0;
  [first, third] = [third, first];
  [second, first] = [`${first}!`, second.length];
  console.log(first, second, third);

  // The values come first, then the parts of each target and its assignment.
  const log: string[] = [];
  const note = <T>(text: string, value: T): T => {
    log.push(text);
    return value;
  };
  const numbers = [10, 20, 30];
  [numbers[note("target 0", 0)], numbers[note("target 1", 1)]] = [
    note("value 0", numbers[1]!),
    note("value 1", numbers[0]!),
  ];
  console.log(log.join(", "), numbers.join());

  // Elements that aren't there.
  const swap = (values: (number | undefined)[], i: number, j: number) => {
    [values[i], values[j]] = [values[j], values[i]];
    return `${values.length} ${values.join()} ${i in values} ${j in values}`;
  };
  console.log(swap([1, 2, 3], 2, 0), swap([1, 2], 1, 1), swap([1, 2], 0, 3), swap([1, , 3], 1, 2), swap([1], 0.5, 0));

  let index = 0;
  [index, numbers[index]] = [2, 99];
  console.log(index, numbers.join());
  lists();
}
