export class Vector {
  x: number;
  y: number;
  #reads = 0;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }

  add(other: Vector): Vector {
    return new Vector(this.x + other.x, this.y + other.y);
  }

  length(): number {
    this.#reads++;
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }

  reads(): number {
    return this.#reads;
  }
}

/** Constructed here, and only named elsewhere. */
export class Unused {
  value = 1;
}

/** Another module uses it as a value. */
export class Named {
  value = 2;
}
