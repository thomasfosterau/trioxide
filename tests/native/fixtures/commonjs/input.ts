// TypeScript's syntax for CommonJS modules. expected.txt is what TypeScript's CommonJS output
// prints in Node.
import Shape = require("./shape.js");
import helpers = require("./helpers.js");
import Counter from "./counter.js";
import { start, next } from "./counter.js";
import * as path from "./helpers.js";
import type Unused = require("./nothing.js");

export function main(): void {
  const shape = new Shape(3);
  console.log(shape.area(), Shape.unit.area(), shape instanceof Shape);
  const options: Shape.Options = { side: Shape.defaults.side };
  console.log(options);

  console.log(helpers.double(4), Object.keys(helpers).sort(), helpers.default("x"));
  console.log(path.double === helpers.double);

  console.log(start, Counter.start, next(), Counter.next(), next.name);
  Counter.next = () => -1;
  console.log(next(), Counter.next());
  let unused: Unused | undefined;
  console.log(unused);
}
