export abstract class Shape {
  static readonly kinds: string[] = ['square', 'circle'];
  static create(kind: string, size: number): Shape {
    return kind === 'square' ? new Square(size) : new Circle(size);
  }
  constructor(protected readonly size: number) {}
  abstract area(): number;
}
class Square extends Shape {
  area(): number {
    return this.size ** 2;
  }
}
class Circle extends Shape {
  area(): number {
    return Math.round(Math.PI * this.size ** 2);
  }
}
