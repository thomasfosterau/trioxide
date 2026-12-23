// Operators on every type, coercion, precedence, compound and logical assignment, optional chains.

const values: any[] = [undefined, null, true, false, 0, -0, 1, -1, 1.5, NaN, Infinity, "", "0", "1", "a", " 12 ", "0x1f", "1e3", 10n, -3n, [], [1], [1, 2], {}, { valueOf: () => 7 }, { toString: () => "str" }];
const show = (v: any) => { try { v = v(); return typeof v === "bigint" ? v + "n" : Object.is(v, -0) ? "-0" : typeof v === "string" ? JSON.stringify(v) : String(v); } catch (e: any) { return e.name + ": " + e.message; } };

export function main() {
  for (const a of values) {
    console.log([() => +a, () => -a, () => ~a, () => !a, () => typeof a, () => a + 1, () => a + "s", () => `${a}`].map(show).join(" | "));
  }
  const binary: [string, (a: any, b: any) => any][] = [
    ["+", (a, b) => a + b], ["-", (a, b) => a - b], ["*", (a, b) => a * b], ["/", (a, b) => a / b], ["%", (a, b) => a % b], ["**", (a, b) => (Math.abs(b) > 3 || b % 1 ? 0 : a ** b)],
    ["&", (a, b) => a & b], ["|", (a, b) => a | b], ["^", (a, b) => a ^ b], ["<<", (a, b) => a << b], [">>", (a, b) => a >> b], [">>>", (a, b) => a >>> b],
    ["==", (a, b) => a == b], ["===", (a, b) => a === b], ["<", (a, b) => a < b], ["<=", (a, b) => a <= b], [">", (a, b) => a > b], [">=", (a, b) => a >= b],
    ["&&", (a, b) => a && b], ["||", (a, b) => a || b], ["??", (a, b) => a ?? b],
  ];
  for (const [name, f] of binary) {
    let line = name;
    for (const a of values) for (const b of values) line += " " + show(() => f(a, b));
    console.log(line);
  }
  let n = 5;
  console.log(n++, n, ++n, n--, --n, (n += 2), (n -= 1), (n *= 3), (n /= 2), (n %= 4), (n **= 3), (n <<= 2), (n >>= 1), (n >>>= 1), (n &= 7), (n |= 8), (n ^= 3));
  let big = 5n;
  console.log(big++, ++big, big--, -big, big ** 70n, big / 2n, big % 3n, big << 65n, big >> 1n, ~big, big & 3n, BigInt.asIntN(8, 255n), 0xffn, 1_000n);
  let u: any, z: any = 0, s: any = "s";
  console.log((u ??= 1), (z ||= 2), (s &&= 3), (u ??= 9), (z ||= 9), u, z, s);
  const o: any = { a: { b: [() => 42], c: null }, count: 0, get d() { this.count++; return this; } };
  console.log(o?.a?.b?.[0]?.(), o.x?.y.z.w, o.a.c?.d(), o.nope?.(), o?.["a"]?.["b"].length, delete o?.a?.c, "c" in o.a, delete o.zz?.y);
  o.d.count += 5; o.d["count"]++;
  console.log(o.count);
  const key = { toString() { console.log("key"); return "k"; } };
  const t: any = {};
  t[key as any] = 1; t[key as any];
  console.log(t);
  console.log(0.1 + 0.2, 1 / 3, 1e21, 1e-7, 123456789012345680000, 5e-324, 1.7976931348623157e308, 0xff, 0b101, 0o17, 1_000_000, .5, 5.);
  console.log(-7 % 3, 7 % -3, -0 % 5, 5 % 0, 2 ** -1, (-8) ** (1 / 3), 2 ** 3 ** 2, (-2) ** 2);
  console.log(1 << 31, 1 << 32, -1 >>> 0, -1 >> 31, 2 ** 32 | 0, 2 ** 53 + 1, 4294967295 >> 0, 3.7 | 0, -3.7 | 0);
  console.log("b" > "a", "B" > "a", "10" < "9", 10 < 9, "10" < 9 as any, null >= 0 as any, undefined == null, NaN != NaN, [1] == 1 as any, "a" < "ab");
  console.log(typeof null, typeof (() => 0), typeof Symbol(), typeof 1n, typeof class {}, void 0);
  console.log("x" in { x: 1 }, 0 in [1], [] instanceof Array, [] instanceof Object, Object.create(null) instanceof Object);
  console.log([] + [], [] + ({} as any), [1, 2] + "", +[], +{}, +[5], +"  ", 1 + +"1", "3" * ("4" as any) as any, 1 - ("x" as any));
  const order: string[] = [];
  const at = (name: string, v: any) => (order.push(name), v);
  at("obj", { f(...a: any[]) { order.push("call"); } })[at("prop", "f")](at("arg1", 1), at("arg2", 2));
  at("x", 1) + at("y", 2) * at("z", 3);
  at("t", {})[at("k", "k")] = at("v", 1);
  console.log(order.join(" "));
  console.log(true ? 1 : 0, (null as any) || (0 as any) || "last", 1 && 2 && 3, null ?? undefined ?? 0);
  console.log(show(() => Symbol("x") + ""), show(() => +Symbol("x")), show(() => 1n + (1 as any)), show(() => 1n / 0n), show(() => BigInt(1.5)), show(() => BigInt("x")));
  console.log(1n < 2, 2n == 2 as any, 2n === 2 as any, 1n < "2" as any, 0n ? 1 : 2, 10n > 9.5, BigInt("0x10"), Number(2n ** 64n), parseInt("12px"), parseFloat("3.14abc"));
}
