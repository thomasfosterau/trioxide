// `map` and the like call the constructor of a class that extends `Array` with a length, whatever the
// class declares its parameters to be.
class Cart extends Array<number> {
  owner: string;
  #label: string;
  constructor(owner: string) {
    super();
    const label: string = owner;
    this.owner = owner;
    this.#label = label;
  }
  get label(): string {
    return this.#label;
  }
}
class Named extends Cart {
  constructor(readonly kind: string) {
    super(kind);
  }
}

export function main() {
  const seen: any[] = [Cart, Named];
  for (const it of [new Cart("Ann"), new Named("Bo")]) {
    it.push(1, 2, 3);
    const other = it.map((n) => n * 2);
    const few = it.filter((n) => n > 1);
    console.log(it.owner, it.label, it, other, few);
    console.log((other as any).owner, (few as any).label, other.constructor === seen[0]);
  }
}
