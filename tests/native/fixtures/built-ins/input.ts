// Every own property of the built-in objects, with its attributes and the length and name of
// functions.
import { URL, URLSearchParams } from "node:url";

/** What Node 22 doesn't have yet. */
const newer = new Set([
  "ArrayBuffer.prototype.immutable", "ArrayBuffer.prototype.sliceToImmutable", "ArrayBuffer.prototype.transferToImmutable",
  "Atomics.pause",
  "DataView.prototype.getFloat16", "DataView.prototype.setFloat16", "Date.prototype.toTemporalInstant", "Error.isError",
  "Intl.DurationFormat", "Intl.Locale.prototype.firstDayOfWeek", "Intl.Locale.prototype.getCalendars",
  "Intl.Locale.prototype.getCollations", "Intl.Locale.prototype.getHourCycles", "Intl.Locale.prototype.getNumberingSystems",
  "Intl.Locale.prototype.getTextInfo", "Intl.Locale.prototype.getTimeZones", "Intl.Locale.prototype.getWeekInfo",
  "Intl.Locale.prototype.variants",
  "Iterator.concat",
  "Iterator.prototype.Symbol(Symbol.dispose)", "Iterator.prototype.chunks", "Iterator.prototype.includes",
  "Iterator.prototype.join", "Iterator.prototype.windows", "Iterator.zip", "Iterator.zipKeyed", "Map.prototype.getOrInsert",
  "Map.prototype.getOrInsertComputed", "Math.f16round", "Math.sumPrecise", "Promise.allKeyed", "Promise.allSettledKeyed", "Promise.try", "RegExp.escape", "Symbol.metadata",
  "Uint8Array.fromBase64", "Uint8Array.fromHex", "Uint8Array.prototype.setFromBase64", "Uint8Array.prototype.setFromHex",
  "Uint8Array.prototype.toBase64", "Uint8Array.prototype.toHex",
  "WeakMap.prototype.getOrInsert", "WeakMap.prototype.getOrInsertComputed",
]);
/** What only Node or V8 has, or has differently. */
const own = new Set([
  "Error.prepareStackTrace", "Error.prototype.stack", "Function.prototype.arguments", "Function.prototype.caller",
  "Symbol.dispose", "Symbol.asyncDispose", "URL.createObjectURL", "URL.revokeObjectURL",
  "Event.prototype.isTrusted", "AbortSignal.prototype.onabort.get.prototype",
  "queueMicrotask.prototype", "structuredClone.prototype",
  // V8 gives these setters that do nothing.
  ...["$1", "$2", "$3", "$4", "$5", "$6", "$7", "$8", "$9", "lastMatch", "$&", "lastParen", "$+",
    "leftContext", "$`", "rightContext", "$'"].map((name) => `RegExp.${name}`),
]);

const roots: Record<string, unknown> = {
  Object, Function, Array, String, Number, Boolean, Symbol, BigInt, Math, JSON, Reflect, Proxy, Promise,
  Map, Set, WeakMap, WeakSet, WeakRef, FinalizationRegistry, Date, RegExp, Error, EvalError, RangeError,
  ReferenceError, SyntaxError, TypeError, URIError, AggregateError, ArrayBuffer, SharedArrayBuffer, DataView,
  Atomics, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array,
  Float32Array, Float64Array, BigInt64Array, BigUint64Array, Iterator, Intl,
  AbortController, AbortSignal, Event, EventTarget, DOMException, TextEncoder, TextDecoder, URL, URLSearchParams,
  parseInt, parseFloat, isNaN, isFinite, encodeURI, encodeURIComponent, decodeURI, decodeURIComponent, escape, unescape,
  structuredClone, queueMicrotask,
  GeneratorProto: Object.getPrototypeOf(function* () {}), AsyncProto: Object.getPrototypeOf(async function () {}),
  AsyncGeneratorProto: Object.getPrototypeOf(async function* () {}),
  ArrayIterator: Object.getPrototypeOf([][Symbol.iterator]()), MapIterator: Object.getPrototypeOf(new Map().entries()),
  SetIterator: Object.getPrototypeOf(new Set().entries()), StringIterator: Object.getPrototypeOf(""[Symbol.iterator]()),
  RegExpIterator: Object.getPrototypeOf("".matchAll(/a/g)), IteratorHelper: Object.getPrototypeOf([].values().map((x) => x)),
  TypedArray: Object.getPrototypeOf(Int8Array),
};
const seen = new Set<object>();
const lines: string[] = [];
function walk(name: string, value: unknown): void {
  if ((typeof value !== "object" && typeof value !== "function") || value === null || seen.has(value)) return;
  seen.add(value);
  for (const key of Reflect.ownKeys(value)) {
    const d = Reflect.getOwnPropertyDescriptor(value, key)!;
    const path = `${name}.${String(key)}`;
    if (newer.has(path) || own.has(path)) continue;
    if (typeof key === "symbol" && !key.description!.startsWith("Symbol.")) continue;
    const flags = `${d.writable ? "w" : ""}${d.enumerable ? "e" : ""}${d.configurable ? "c" : ""}${d.get ? "g" : ""}${d.set ? "s" : ""}`;
    const v = d.value;
    const shown = typeof v === "function" ? `f(${v.length},${v.name})` : typeof v === "object" ? "object" : String(v);
    lines.push(`${path} ${flags} ${shown}`);
    walk(path, v);
    if (d.get) walk(`${path}.get`, d.get);
  }
}
export function main(): void {
  for (const [name, value] of Object.entries(roots)) walk(name, value);
  console.log(lines.sort().join("\n"));
}
