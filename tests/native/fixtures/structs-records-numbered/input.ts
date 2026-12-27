type Counts = Record<number, number>;
interface User { id: number; name: string }
export function main(): void {
  const counts: Counts = {};
  for (const n of [5, 3, 5, 0, -0, 10, 3, 1.5, -2, 1e21, NaN, 4294967295, 4294967294]) counts[n] = (counts[n] ?? 0) + 1;
  console.log(counts, JSON.stringify(counts), Object.keys(counts));
  for (const key in counts) {
    if (key === "3") delete counts[5];
    console.log(key, counts[key], Number(key) + 1);
  }
  console.log(5 in counts, "3" in counts, "1.5" in counts, Object.hasOwn(counts, 10), counts["1e+21"], counts["03"]);
  for (const [key, value] of Object.entries(counts)) console.log(key.length, value);
  console.log(Object.values(counts).join());
  const users: User[] = [{ id: 7, name: "seven" }, { id: 2, name: "two" }];
  const byId: Record<number, User> = {};
  for (const user of users) byId[user.id] = user;
  console.log(byId, byId[7]?.name, byId[9]?.name);
  const copy = { ...byId, [3]: { id: 3, name: "three" } };
  console.log(Object.keys(copy), Object.keys(byId));
  const groups: Record<number, User[]> = {};
  for (const user of users) (groups[user.id % 5] ??= []).push(user);
  console.log(JSON.stringify(groups));
  const names: Record<string | number, string> = { a: "x", 12: "y" };
  names[2] = "z";
  names["b" + users.length] = "w";
  names["1" + users.length] = "changed";
  console.log(names, names[12], names["12"]);
  const from: Record<number, string> = Object.fromEntries(users.map((it) => [it.id, it.name]));
  console.log(from[2], from[users[0]!.id], from);
  const memo: { [n: number]: number } = {};
  const fib = (n: number): number => {
    if (n < 2) return n;
    if (memo[n] !== undefined) return memo[n]!;
    return (memo[n] = fib(n - 1) + fib(n - 2));
  };
  console.log(fib(60), Object.keys(memo).length);
  delete memo[60];
  memo[60]!++;
  memo[59]! += 2;
  console.log(memo[60], memo[59]);
  const many: Counts = {};
  for (let i = 100; i > 0; i--) many[(i * 37) % 101] = i;
  console.log(Object.keys(many).join(), Object.values(many).join());
}
