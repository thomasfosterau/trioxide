export class Circle {
  r: number;

  constructor(r: number) {
    this.r = r;
  }

  area(): number {
    return this.r * this.r * 3;
  }
}

export class Square {
  side = 2;
  label: string;

  constructor(label = 'square') {
    this.label = label;
  }

  area(): number {
    return this.side ** 2;
  }
}

export class Big extends Square {
  #extra = 1;

  constructor(label: string) {
    super(`${label}!`);
    this.side = 10;
  }

  override area(): number {
    return super.area() + this.#extra;
  }
}

export class Plain extends Square {}
