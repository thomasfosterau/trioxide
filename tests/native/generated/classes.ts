// Classes and destructuring: fields, private members, accessors, `super`, defaults and rests.

abstract class Shape {
  static #made = 0;
  readonly tags: string[] = [];
  constructor(protected name = 'shape') {
    Shape.#made++;
  }
  static get made() {
    return Shape.#made;
  }
  abstract area(): number;
  describe({ unit = 'cm', ...rest }: { unit?: string; digits?: number } = {}) {
    const [first, ...others] = this.tags;
    return [this.name, this.area(), unit, rest, first, others];
  }
}

class Square extends Shape {
  constructor(private side: number) {
    super('square');
  }
  area() {
    return this.side ** 2;
  }
  override describe(options?: { unit?: string }) {
    return super.describe(options).concat('!');
  }
}

console.log(new Square(3).describe(), Shape.made);
