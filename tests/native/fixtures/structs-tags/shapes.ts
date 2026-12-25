export type Shape =
  | { kind: "circle"; radius: number }
  | { kind: "square"; side: number }
  | { kind: "group"; of: Shape[]; name?: string };

export function area(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return Math.round(Math.PI * shape.radius ** 2);
    case "square":
      return shape.side ** 2;
    case "group":
      return shape.of.reduce((sum, it) => sum + area(it), 0);
  }
}

export function square(side: number): Shape {
  return { kind: "square", side };
}
