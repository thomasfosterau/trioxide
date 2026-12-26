function kept(numbers: number[], test: (it: number) => boolean): number[] {
  return numbers.filter(test);
}

function counted(numbers: number[], test: (it: number) => boolean): number {
  if (numbers.length === 0) return -1;
  return numbers.filter(test).length;
}

// The function is used more often than it is made.
function rounds(numbers: number[], change: (it: number) => number): number[] {
  let result = numbers;
  for (let i = 0; i < 2; i++) result = result.map(change);
  return result;
}

// It would get another name.
function held(run: () => void): { run: () => void } {
  return { run };
}

export function main(): void {
  const numbers = [1, 2, 3, 4];
  const least = numbers.length / 2;
  console.log(kept(numbers, (it) => it > least).join());
  const found = counted(numbers, (it) => it < least);
  console.log(found);
  const changed = rounds(numbers, (it) => it * 2);
  console.log(changed.join());
  console.log(JSON.stringify(held(() => {}).run.name));
}
