/** Methods whose callee is proven are Rust functions that take `this` first. */

class Vector {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  dot(other: Vector): number {
    return this.x * other.x + this.y * other.y;
  }
  length(): number {
    return Math.sqrt(this.dot(this));
  }
  /** An arrow function shares its `this`. */
  scaled(factors: number[]): number[] {
    return factors.map((factor) => factor * this.x);
  }
  static origin = 0;
  /** Needs the class's function object. */
  all(...rest: number[]): number {
    return rest.length + arguments.length;
  }
}

const vectors: (Vector | null)[] = [new Vector(3, 4), null];
for (const vector of vectors) {
  try {
    console.log(vector!.length(), vector!.scaled([1, 2]), vector!.all(1));
  } catch (error) {
    console.log((error as Error).message);
  }
}
