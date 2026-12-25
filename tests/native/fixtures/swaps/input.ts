interface Named {
  name: string;
}

/** Swaps, which need no array, unless the program changes what makes one iterable. */
export function main(): void {
  const list: Named[] = [{ name: "a" }, { name: "b" }, { name: "c" }];
  [list[0], list[2]] = [list[2]!, list[0]!];
  console.log(list.map((it) => it.name).join());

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

  let index = 0;
  [index, numbers[index]] = [2, 99];
  console.log(index, numbers.join());
}
