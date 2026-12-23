console.log("shape runs");
class Shape {
  static unit = new Shape(1);
  constructor(private readonly side: number) {}
  area(): number {
    return this.side ** 2;
  }
}
namespace Shape {
  export interface Options {
    side: number;
  }
  export const defaults: Options = { side: 2 };
}
export = Shape;
