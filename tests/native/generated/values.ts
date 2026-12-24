export function words(count: number) {
  const list = ["b", "a"];
  list.push(String(count));
  list[4] ??= "last";
  return list.sort().join("-") + list.includes("a");
}

export function sieve(count: number) {
  const flags = new Array(count).fill(true);
  flags[0] = false;
  let total = 0;
  for (const flag of flags) if (flag) total++;
  return total;
}

export function cyclic() {
  const list: any[] = [1, null];
  list.push(() => list.length);
  return list[2]();
}
