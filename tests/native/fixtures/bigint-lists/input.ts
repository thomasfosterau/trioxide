// Lists that only hold BigInts whose range is known, which are kept as integers.

/** Sums, by element and by index. */
function totals(count: number): string {
  const prices: bigint[] = [];
  for (let i = 0; i < count; i++) prices.push(BigInt(i * 199));
  let total = 0n;
  for (const price of prices) total += (price * 110n) / 100n;
  for (let i = 0; i < prices.length; i++) {
    const price = prices[i]!;
    if (price > 300n) total -= price;
  }
  return `${total} ${prices}`;
}

/** Ways to make an amount, of which each reads and changes elements. */
function ways(amount: number, modulus: bigint): bigint {
  const found: bigint[] = new Array(amount + 1).fill(0n);
  found[0] = 1n;
  for (const coin of [1, 5, 10, 25]) {
    for (let j = coin; j <= amount; j++) found[j] = (found[j]! + found[j - coin]!) % modulus;
  }
  return found[amount]!;
}

/** All 64 bits, so that no `u64` is left for `undefined`. */
function mixed(rounds: number): string {
  const lanes: bigint[] = [];
  for (let i = 0; i < 5; i++) lanes.push(BigInt.asUintN(64, BigInt(i) * 0x9e3779b97f4a7c15n - 1n));
  for (let round = 0; round < rounds; round++) {
    for (let i = 0; i < lanes.length; i++) {
      const x = lanes[i]! ^ lanes[(i + 2) % 5]!;
      lanes[i] = ((x << 13n) | (x >> 51n)) & 0xffffffffffffffffn;
    }
  }
  return lanes.map((lane) => lane.toString(16)).join();
}

/** Elements that aren't there, which are neither less nor more than others. */
function missing(): void {
  const list: bigint[] = [18446744073709551615n, 2n];
  list[3] = 5n;
  const largest = -9223372036854775808n;
  const least: bigint[] = [largest, 0n];
  const at = (index: number): bigint | undefined => list[index];
  console.log(list, list.length, 2 in list, list[2], at(9), list[-1] === undefined, list[0] !== undefined);
  console.log(list[2]! < 1n, list[2]! >= 1n, list[2]! === list[9]!, list[2]! !== list[1]!, list[1]! <= 2n, list[1]! == 2n);
  console.log(list[2] ?? 7n, list[1] || 7n, least[1] || 7n, least[0], least[0]! < least[1]!, list[1] ? "yes" : "no", list[2] ? "yes" : "no");
  console.log(Number(list[1]), Number(list[2]), String(list[2]), `${list[3]} ${typeof list[3]} ${typeof list[2]}`);
  let last: bigint | undefined;
  for (const value of least) last = value;
  console.log(last, least.pop(), least.pop(), least.pop(), least.at(-1));
  try {
    console.log(list[2]! + 1n);
  } catch (error) {
    console.log((error as Error).message);
  }
  try {
    console.log(BigInt.asIntN(64, list[2]!));
  } catch (error) {
    console.log((error as Error).name);
  }
  const kept = new Map<number, bigint>();
  try {
    list[0] = (kept.get(0) ?? list[2]!) & list[9]! & 0xffffn;
  } catch (error) {
    console.log((error as Error).message);
  }
}

/** Methods, and functions that they call. */
function methods(): void {
  const list = [30n, -4n, 9007199254740993n, 0n, -4n];
  console.log(list.includes(-4n), list.includes(5n), list.indexOf(-4n), list.lastIndexOf(-4n), list.indexOf(5n));
  console.log(list.find((x) => x < 0n), list.find((x) => x > 1n << 60n), list.findIndex((x) => x === 0n));
  console.log(list.filter((x) => x % 2n === 0n), list.map((x) => x * 2n), list.some((x) => x > 30n), list.every((x) => x > 0n));
  console.log(list.reduce((sum, x) => sum + x, 0n), list.slice(1, 3), [...list, 1n], list.concat([2n]));
  list.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  console.log(list.join(" "), list.reverse(), list.shift(), list.unshift(8n, 9n), list.splice(1, 2), list);
  list.forEach((x, i) => {
    list[i] = BigInt.asIntN(32, x << 3n);
  });
  list[0]! += 5n;
  list[1]!--;
  list[7] ??= 11n;
  console.log(list, list.length);
}

interface Account {
  readonly entries: bigint[];
  largest?: bigint;
}

function account(): string {
  const account: Account = { entries: [] };
  for (const amount of [5n, 90n, -20n]) {
    account.entries.push(amount);
    if (account.largest === undefined || amount > account.largest) account.largest = amount;
  }
  const byName = new Map<string, bigint>([["a", account.entries[0]!]]);
  byName.set("b", (byName.get("a") ?? 0n) + account.entries[1]!);
  return `${account.largest} ${[...byName.values()]} ${byName.get("c")}`;
}

/** Without a range, and next to other values. */
function others(value: bigint): unknown[] {
  const growing = [1n];
  for (let i = 0; i < 100; i++) growing.push(growing[i]! * value);
  const both: (bigint | string | null)[] = [1n, "1", null];
  const nested = [[1n, 2n], [3n]];
  return [growing[100], both, nested.map((row) => row.reduce((a, b) => a + b)), nested];
}

export function main(): void {
  console.log(totals(5));
  console.log(ways(100, 1000000007n), ways(300, 97n));
  console.log(mixed(3));
  missing();
  methods();
  console.log(account());
  console.log(others(12n));
}
