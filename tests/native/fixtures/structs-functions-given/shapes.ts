export type Shape =
    | { kind: "circle"; radius: number }
    | { kind: "square"; side: number }
    | { kind: "group"; items: Shape[] };

export function area(shape: Shape): number {
    switch (shape.kind) {
        case "circle":
            return Math.round(Math.PI * shape.radius ** 2);
        case "square":
            return shape.side * shape.side;
        case "group":
            return shape.items.map(area).reduce(add, 0);
    }
}

function add(a: number, b: number): number {
    return a + b;
}

export async function later(shape: Shape): Promise<number> {
    await null;
    return area(shape) + 1;
}

export function grow(shape: Shape, by: number): Shape {
    switch (shape.kind) {
        case "circle":
            return { kind: "circle", radius: shape.radius + by };
        case "square":
            return { kind: "square", side: shape.side + by };
        case "group":
            return { kind: "group", items: shape.items.map(grow) };
    }
}
