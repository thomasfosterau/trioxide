import { make, multiply } from './helpers.js';
import * as Unused from './unused.js';

export const area = (shape) => multiply(shape.width, shape.height);

export class Square {
  static of(size) {
    return new Square(size);
  }
  constructor(size) {
    this.size = size;
  }
  area() {
    return area({ width: this.size, height: this.size });
  }
}

function Point() {}
Point.prototype = { x: 0 };
export const origin = /* @__PURE__ */ make(() => new Point());
export const { evaluate: evaluated, other = evaluated } = Unused, last = 1;
