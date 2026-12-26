export const Shape = class {
  constructor(readonly name: string) {}
  area(): number {
    return 0;
  }
  show(): string {
    return `${this.name} ${this.area()}`;
  }
};

export var Square = class Square extends Shape {
    #side: number;
    static made = 0;
    constructor(side: number) {
      super('square');
      this.#side = side;
      Square.made++;
    }
    override area(): number {
      return this.#side ** 2;
    }
    static of(side: number): Square {
      return new Square(side);
    }
  },
  corners = 4;

export type Square = InstanceType<typeof Square>;

export function unit(): Square {
  return Square.of(1);
}
