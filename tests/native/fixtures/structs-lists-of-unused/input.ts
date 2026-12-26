// A list that holds instances which nothing uses as such, and objects of literals.
class Point {
  constructor(readonly x: number) {}
}
class Named extends Point {
  constructor(
    x: number,
    readonly name: string,
  ) {
    super(x);
  }
}

const kept: unknown[] = [null, null, null, null];
const keep = (at: number, value: unknown) => {
  kept[at & 3] = value;
};
const makers = [Point, Named];

export function main() {
  for (let i = 0; i < 5; i++) keep(i, new makers[1](i, "n" + i));
  for (let i = 5; i < 7; i++) keep(i, { i });
  console.log(kept.length, kept);
}
