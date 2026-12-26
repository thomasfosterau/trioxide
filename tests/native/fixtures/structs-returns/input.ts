// Functions that return instances from `try` statements and loops.

class Point {
  constructor(public x: number) {}
}

function parsed(text: string): Point {
  try {
    if (text === "bad") throw new Error("not a number");
    return new Point(Number(text));
  } catch (error) {
    console.log("caught", (error as Error).message);
    return new Point(-1);
  } finally {
    console.log("finally", text);
  }
}

function replaced(): Point {
  try {
    return new Point(1);
  } finally {
    // This one wins.
    return new Point(2);
  }
}

function continued(): Point {
  for (let i = 0; ; i++) {
    try {
      if (i === 2) return new Point(i);
      return new Point(100);
    } finally {
      if (i < 2) continue;
    }
  }
}

function find(points: Map<string, Point>, x: number): Point | undefined {
  for (const [name, point] of points) {
    if (point.x === x) {
      console.log("found", name);
      return point;
    }
  }
  return undefined;
}

function first(texts: Iterable<string>): Point | null {
  for (const text of texts) {
    try {
      if (text.length > 1) return new Point(text.length);
    } finally {
      console.log("looked at", text);
    }
  }
  return null;
}

function* texts() {
  try {
    yield "a";
    yield "bcd";
    yield "ef";
  } finally {
    console.log("closed");
  }
}

function nested(depth: number): Point {
  try {
    try {
      if (depth > 0) return nested(depth - 1);
      return new Point(depth);
    } finally {
      console.log("inner", depth);
    }
  } finally {
    console.log("outer", depth);
  }
}

function size(text: string): number {
  try {
    return text.length;
  } finally {
    console.log("measured");
  }
}

function maybe(text: string): number | undefined {
  try {
    if (text === "") return;
    return text.length;
  } finally {
    console.log("tried");
  }
}

async function later(x: number): Promise<number> {
  const point = await made(x);
  return point.x;
}

async function made(x: number): Promise<Point> {
  try {
    await null;
    return new Point(x);
  } finally {
    await null;
    console.log("made", x);
  }
}

class Shelf {
  "quoted" = 1;
  ["computed"] = 2;
  static total: number;
  static {
    const half = 20;
    this.total = half * 2;
    console.log("static block", Shelf.total);
  }
  "method"() {
    return this.computed + Shelf.total;
  }
  sum() {
    return this.computed + this["quoted"] + this["method"]();
  }
}

export async function main(): Promise<void> {
  console.log(parsed("12").x, parsed("bad").x, replaced().x, continued().x);
  const points = new Map([
    ["one", new Point(1)],
    ["two", new Point(2)],
  ]);
  console.log(find(points, 2)?.x, find(points, 3)?.x);
  console.log(first(texts())?.x, first(["x"])?.x);
  console.log(nested(2).x, size("four"), maybe(""), maybe("abc"));
  console.log(await later(9));
  console.log(new Shelf().sum());
}
