// Exports that are read from the namespace objects of other modules.
import { shapes } from "./index.js";
import * as all from "./index.js";
import * as own from "./shapes.js";

export function main() {
  console.log(shapes.area(2, 3), own.area(4, 5), all.shapes.area(1, 2), shapes.twice("a"));
  // What is called on the namespace object can use it.
  console.log(own.own(), shapes.own?.(), (0, own.own as any).call({ a: 1 }));
  console.log(own.made(1), shapes.made?.(2), shapes.tag`a${1}b`, shapes.owner`x`);
  const { area } = shapes;
  console.log(area(3, 3), [1, 2].map(shapes.twice), typeof shapes.area, shapes.area.name);
  shapes.bump();
  own.bump();
  console.log(own.count, shapes.count, shapes.limit + own.limit, own.default, own["the area"](5, 5));
  console.log(new shapes.Point(3).x, own.Point.origin().x, Object.keys(shapes));
  shapes.replace();
  console.log(shapes.replaced(), own.replaced());
  for (const attempt of [
    () => (shapes as any).nope(1),
    () => (shapes as any).limit(1),
    () => (own.limit as any)(1),
    () => (all.shapes.made(1) as any)(),
  ]) {
    try {
      attempt();
    } catch (error) {
      console.log(String(error));
    }
  }
  {
    const shapes = { area: () => "inner" };
    console.log(shapes.area());
  }
}
