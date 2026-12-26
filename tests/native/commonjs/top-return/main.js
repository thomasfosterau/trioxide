'use strict';
// What only a function can have at its top.
const module_ = { exports };
class Point {
  constructor(x) {
    this.x = x;
  }
}
console.log(new Point(arguments.length).x, new.target, module_.exports === module.exports);
if (new Point(1).x === 1) return;
console.log('never');
