// Arrays, strings, numbers, JSON, Map, Set, typed arrays: the library that programs use most.

export function main() {
  const a = [5, 1, 4, 2, 3];
  console.log(a.toSorted(), a.sort((x, y) => y - x), a.reverse(), a.with(0, 9), a.toSpliced(1, 2, 7, 8), a.splice(1, 2, 10), a);
  console.log(a.indexOf(10), a.includes(NaN), [NaN].includes(NaN), a.find((x) => x > 3), a.findLast((x) => x > 3), a.findIndex((x) => x > 100), a.at(-1));
  console.log([[1, [2, [3]]], 4].flat(Infinity), [1, 2].flatMap((x) => [x, x * 2]), Array.from("abc", (c, i) => c + i), Array.of(7), Array(3), Array(3).fill(0), [, 1, , 2]);
  console.log([3, 20, 100].sort(), ["b", undefined, "a"].sort(), [1, 2, 3].reduceRight((x: any, y) => x + "-" + y), [1, 2, 3, 4].copyWithin(0, 2), [1, 2, 3].fill(0, 1));
  const sparse = [1]; sparse[4] = 5; sparse.length = 6;
  console.log(sparse, sparse.length, 2 in sparse, sparse.map((x) => x * 2), Object.keys(sparse), sparse.join("|"));
  const extra: any = [1, 2]; extra.name = "x"; extra["-1"] = 0; console.log(extra, extra.length);
  try { new Array(-1); } catch (e) { console.log(String(e)); }
  try { [].reduce((x) => x); } catch (e) { console.log(String(e)); }
  console.log(Array.isArray(a), a.keys().next(), [...a.entries()], a.concat([1], 2 as any, [[3]] as any), a.slice(-2), a.lastIndexOf(1), a.some((x) => x > 9), a.every(Number.isInteger));
  console.log("Hello".charAt(1), "Hello".charCodeAt(1), "😀".codePointAt(0), "abc".slice(-2), "abc".substring(2, 0), "a-b".split("-"), "abc".at(-1), " x ".trim() + "|", " x ".trimStart() + "|", "ab".repeat(2), "abc".includes("b"), "abc".startsWith("b", 1), "x".concat("y", 1 as any), "ß".toUpperCase(), "a\u0301".normalize("NFC").length, "a".localeCompare("b"), String.raw`\n${1}`, String.fromCharCode(65, 66), String.fromCodePoint(128512), "abc"[1], "abc".length);
  console.log((25).toString(2), (255).toString(16), (0.1).toString(3), (1234.5678).toFixed(2), (0.000001234).toExponential(2), (1234.5678).toPrecision(6), (1e21).toFixed(2), (-1.5).toFixed(0), (2.5).toFixed(0), (1.005).toFixed(2), Number("0b11"), Number(""), Number(" 1 "), Number.parseFloat("1.5e3x"), Number.MAX_SAFE_INTEGER, Number.EPSILON, (1234567.891).toLocaleString(), (5).toString().padStart(3, "0"));
  console.log(Math.round(-0.5), Math.round(2.5), Math.max(), Math.min(1, NaN), Math.sign(-3), Math.trunc(-1.5), Math.hypot(3, 4), Math.clz32(1), Math.imul(3, 4), Math.fround(5.5), Math.cbrt(27), Math.log2(8), Math.atan2(1, 1));
  console.log(JSON.stringify({ a: [1, "x", null, undefined, () => 1], b: undefined, c: new Date(0), d: NaN, e: { toJSON: () => "custom" }, "é\n\u2028": "\ud800" }), JSON.stringify([1, { a: 2 }], null, 2), JSON.stringify({ a: 1, b: 2, c: { a: 3 } }, ["a", "c"]), JSON.stringify({ a: 1n < 2n, b: 5 }, (k, v) => (typeof v === "number" ? v * 2 : v), "--"));
  console.log(JSON.parse('{"a":[1,2,{"b":null}],"c":"\\u0041\\n","d":-1.5e-3}'), JSON.parse("[1,2,3]", (k, v) => (Array.isArray(v) ? v : v * 2)), JSON.parse('{"__proto__": 1}'));
  for (const bad of ["", "{", "[1,]", "{a:1}", "01", '"\n"', "nul", "1 2"]) try { JSON.parse(bad); } catch (e) { console.log(String(e)); }
  const m = new Map<any, any>([["a", 1], [NaN, 2], [0, 3]]);
  m.set(-0, 4).set({ k: 1 }, new Map([[1, 2]])); m.delete("a");
  console.log(m, m.get(NaN), m.size, [...m.keys()], new Map([[{ a: 1 }, new Set(["x"])]]), new Map());
  const order = new Map([[1, "a"], [2, "b"], [3, "c"]]); const seen: any[] = [];
  for (const [k] of order) { seen.push(k); if (k === 1) { order.delete(2); order.set(4, "d"); } }
  console.log(seen);
  const s1 = new Set([1, 2, 3]), s2 = new Set([2, 3, 4]);
  console.log(s1.union(s2), s1.intersection(s2), s1.difference(s2), s1.symmetricDifference(s2), s1.isSubsetOf(s2), new Set("hello"), new Set());
  s1.forEach((v, k, s) => { if (v === 1) s.delete(1); }); console.log(s1, Object.groupBy(["a", "bb", "cc"], (x) => x.length), Map.groupBy([1, 2, 3], (x) => x % 2));
  const f = new Float64Array([1.5, 2.5]), u8 = new Uint8Array([1, 2, 300]), clamped = new Uint8ClampedArray([300, -5, 1.5]);
  console.log(f, u8, clamped, new Uint8Array(f.buffer).length, u8.subarray(1), u8.map((x) => x * 2), Array.from(u8), new Int16Array(3), u8.toString(), new BigInt64Array([1n, -1n]), new DataView(new ArrayBuffer(2)));
  const dv = new DataView(new ArrayBuffer(8)); dv.setFloat32(0, 1.5); dv.setInt16(4, -2, true); console.log(dv.getUint8(0), dv.getInt16(4, true), dv.getUint16(4), dv.getFloat32(0), dv.buffer);
  try { new Uint8Array(-1); } catch (e) { console.log(String(e)); }
  try { new Float64Array(new ArrayBuffer(3)); } catch (e) { console.log(String(e)); }
  console.log(new TextEncoder().encode("héy😀"), new TextDecoder().decode(new Uint8Array([104, 195, 169, 255])), btoa("hello"), atob("aGVsbG8="), encodeURIComponent("a b&é/😀"), decodeURIComponent("%C3%A9%20"), encodeURI("a b&é/"), escape("é ü"), isNaN("x" as any), parseInt("0x1f"), parseInt("101", 2));
  console.log("x".anchor('a"b'), new Array(120).fill(0).map((_, i) => i), "long ".repeat(30), { s: "it's", t: 'q"q\'', n: "a\nb" }, ["it's"], [undefined, null], { u: undefined }, -0, [-0], [1.0, "1"], Symbol("s"), [Symbol.iterator], 10n, [10n]);
  console.log("%s is %d years and %i, %f, %j %o %O %% %c styled", "Bob", 42.5, 42.9, "1.5", { a: 1 }, [1], { b: { c: {} } }, "css", "extra", { x: 1 });
  console.error("to stderr"); console.info("info"); console.debug("debug"); console.group("G"); console.log("indented\nlines"); console.groupEnd(); console.log("back");
  console.table([{ a: 1, b: "x" }, { a: 2, c: true }]); console.table([[1, 2], [3, 4]]); console.table(new Map([["k", 1]])); console.table([1, "a"]); console.table([{ a: 1, b: 2 }], ["b"]);
  console.dir({ a: { b: { c: { d: 1 } } } }, { depth: 0 }); console.assert(1 === 1, "no"); console.count(); console.count("x"); console.count(); console.countReset(); console.count();
  const registry = new FinalizationRegistry(() => {}), token = {}, target = {};
  registry.register(target, 1, token);
  const attempt = (run: () => unknown) => { try { return run(); } catch (e) { return String(e); } };
  console.log(registry.unregister(token), registry.unregister(token), attempt(() => registry.register(target, target)),
    attempt(() => registry.register(1 as any, 2)), attempt(() => registry.register(target, 1, 1 as any)), attempt(() => registry.unregister(Symbol.for("x"))));
  for (const constructor of [null, 1, undefined, { [Symbol.species]: null }]) console.log(attempt(() => Object.assign([1], { constructor }).slice()));
  const early = new Date(0); early.setUTCFullYear(-1); console.log(early.toUTCString(), early.toISOString());
}
