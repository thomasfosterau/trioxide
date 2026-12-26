// Sets and maps that may be missing, used through `?.`.

function collect(
  all: number[],
  seen?: Set<number>,
  names?: Map<number, string>,
): number {
  let count = 0;
  for (const it of all) {
    if (!seen?.has(it)) {
      seen?.add(it);
      names?.set(it, `n${it}`);
      count++;
    }
  }
  const same = seen?.add(100);
  const last = names?.set(7, "x")?.set(8, "y");
  seen?.delete(1);
  console.log(same === seen, last === names, same?.size, last?.size);
  return count;
}
export function main(): void {
  console.log(
    collect([1, 2, 2]),
    collect([1, 2, 2], new Set()),
    collect([3, 3], new Set([3]), new Map()),
  );
}
