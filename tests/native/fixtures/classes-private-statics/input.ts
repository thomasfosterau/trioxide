// Private static members that something looks for in values which may not be the class.
class Shape {
  static #made = 0;
  static #label(): string { return 'shape'; }
  static count(): number { Shape.#made += 1; return Shape.#made; }
  label(): string { return (this as unknown as typeof Shape).#label(); }
  static made(of: typeof Shape): number { return of.#made; }
  static isShape(it: object): boolean { return #made in it; }
}
class Plain {
  static #seen = 0;
  static #next(): number { return ++Plain.#seen; }
  id = Plain.#next();
}
export function main(): void {
  console.log(Shape.count(), Shape.made(Shape), Shape.isShape(Shape), Shape.isShape({}));
  console.log(new Shape().label.call(Shape as unknown as Shape));
  try {
    console.log(new Shape().label());
  } catch (error) {
    console.log((error as Error).name);
  }
  console.log(new Plain().id, new Plain().id);
}
