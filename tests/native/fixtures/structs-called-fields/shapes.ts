export class Shape {
  constructor(public name: string, public size: number) {}
  area = (): number => this.size * this.size;
  describe = (unit: string, digits = 1): string => `${this.name} ${this.area().toFixed(digits)}${unit}`;
}

export class Circle extends Shape {
  round = () => Math.round(this.area());
}

// It replaces a field of the class that it extends.
export class Base {
  value = 1;
  read = () => this.value;
  twice = () => this.read() * 2;
}

export class Other extends Base {
  read = () => this.value + 100;
}
