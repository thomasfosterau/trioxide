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

export function longest(text: string) {
  const words = ["a"];
  const isLong = [false];
  for (const letter of `${text}`) {
    words.push(words[0] + letter);
    isLong.push(words[words.length - 1].length > 1);
  }
  for (const flag of isLong) if (flag) words[0] = "long";
  return isLong[3] ? words[0] : words.filter((word) => word === "ab").join();
}

export function isDate(value: unknown): boolean {
  return value instanceof Date;
}
