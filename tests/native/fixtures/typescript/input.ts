// TypeScript's own syntax: enums, namespaces, parameter properties, assertions, overloads, generics.

enum Color { Red, Green = 5, Blue }
enum Name { A = "a", B = "b" }
enum Computed { X = 1 << 3, Y = X | 1, Z = "abc".length }
const enum Inline { One = 1, Two = One * 2 }
declare enum Ambient { Q }
namespace Geometry {
  export const origin = { x: 0, y: 0 };
  export function distance(a: Point, b: Point = origin) { return Math.hypot(a.x - b.x, a.y - b.y); }
  export interface Point { x: number; y: number }
  export namespace Nested { export const deep = "deep"; export class Thing { id = deep; } }
}
namespace Geometry { export const extra = Geometry.distance({ x: 3, y: 4 }); }
import Alias = Geometry.Nested;
class Merged { static base = 1; }
namespace Merged { export const added = 2; }
function fn() { return fn.prop; }
namespace fn { export const prop = "fn prop"; }
interface Animal { speak(): string }
type Json = string | number | Json[] | { [key: string]: Json };
class Dog implements Animal { constructor(private readonly name: string, public age?: number) {} speak() { return this.name; } declare ghost: string; optional?: string; definite!: number; }
abstract class Generic<T extends object = {}> { items: T[] = []; add(this: this, item: T): this { this.items.push(item); return this; } }
class Concrete extends Generic<{ n: number }> {}
function assertIsString(value: unknown): asserts value is string { if (typeof value !== "string") throw new TypeError("not a string"); }
const isNumber = (v: unknown): v is number => typeof v === "number";
const config = { mode: "fast", level: 3 } as const satisfies Record<string, unknown>;
function pick<const T extends object, K extends keyof T>(value: T, ...keys: K[]): Pick<T, K> {
  return Object.fromEntries(keys.map((k) => [k, value[k]])) as Pick<T, K>;
}
export type { Json };

export function main() {
  console.log(Color.Red, Color[5], Color, Name, Computed.X, Computed.Y, Computed.Z, Inline.Two, Object.keys(Color));
  console.log(Geometry.distance({ x: 3, y: 4 }), Geometry.extra, Geometry.Nested.deep, new Alias.Thing(), Geometry.origin);
  console.log(Merged.base, Merged.added, fn());
  const dog = new Dog("rex", 3);
  console.log(dog, dog.speak(), "ghost" in dog, "optional" in dog, dog!.age!);
  console.log(new Concrete().add({ n: 1 }).add({ n: 2 }));
  const v: unknown = "text";
  assertIsString(v);
  console.log(v.length, isNumber(5), <number>(5 as unknown), config, pick({ a: 1, b: 2, c: 3 }, "a", "c"));
  try { assertIsString(5); } catch (e) { console.log(String(e)); }
  let color: Color = Color.Blue;
  switch (color as Color) { case Color.Red: console.log("red"); break; case Color.Blue: console.log("blue"); }
  const tuple: [first: string, second?: number, ...rest: boolean[]] = ["a", 1, true];
  console.log(tuple, tuple satisfies unknown[]);
}
