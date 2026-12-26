// Functions written in the call of an array's method, for arrays that the types don't tell about.
// They have no object as long as the method is the language's own.

const attempt = (run: () => unknown): unknown => {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
};

const parsed = (text: string): any => JSON.parse(text);

const all = (items: any): unknown[] => {
  const seen: unknown[] = [];
  return [
    attempt(() => items.map((item: any, index: number, whole: any) => [item, index, whole === items])),
    attempt(() => items.filter((item: any) => item)),
    attempt(() => items.flatMap((item: any) => [item, [item]])),
    attempt(() => items.flatMap((item: any) => (item === 2 ? item : [, item]))),
    attempt(() =>
      items.forEach((item: any, key: any, whole: any) => {
        seen.push(item, key, whole === items);
      }),
    ),
    seen,
    attempt(() => items.some((item: any) => item === 2)),
    attempt(() => items.every((item: any) => item !== 2)),
    attempt(() => items.find((item: any) => item === undefined)),
    attempt(() => items.findIndex((item: any) => item === undefined)),
    attempt(() => items.findLast((item: any) => item)),
    attempt(() => items.findLastIndex((item: any) => item)),
    attempt(() => items.reduce((sum: any, item: any) => sum + item)),
    attempt(() => items.reduce((sum: any, item: any, index: number) => `${sum} ${item}${index}`, "of")),
    attempt(() => items.reduce((sum: any, item: any) => [sum, item], undefined)),
    attempt(() => items.reduceRight((sum: any, item: any) => `${sum}${item}`)),
    attempt(() => items.reduceRight((sum: any, item: any) => sum + item, "")),
    attempt(() => items.sort((a: any, b: any) => b - a)),
  ];
};

class Scale {
  factor = parsed("3");
  by(items: any): unknown {
    return items.map((item: any) => item * this.factor);
  }
  static of(items: any): unknown {
    return items.map(function (this: unknown, item: any) {
      return [this === undefined, item, arguments.length, new.target === undefined];
    });
  }
}

class Items extends Array<any> {
  override map(visit: any): any {
    return ["own", super.map(visit), typeof visit, visit.name, visit.length];
  }
}

const captures = (items: any): unknown => {
  let count = 0;
  let last: unknown;
  const names = parsed('["a", "b"]');
  const made: (() => unknown)[] = [];
  const mapped = items.map((item: any, index: number) => {
    count += index;
    last = item;
    made.push(() => [item, count, names[index]]);
    return names.map((name: any) => name + item + count);
  });
  return [mapped, count, last, made.map((make) => make())];
};

const changing = (): unknown[] => {
  const growing = parsed("[1, 2, 3]");
  const shrinking = parsed("[1, 2, 3, 4]");
  const holes = parsed("[1, 2, 3, 4]");
  return [
    growing.map((item: any) => (growing.push(item), growing.length)),
    growing,
    shrinking.map((item: any) => (shrinking.pop(), item)),
    shrinking.length,
    holes.map((item: any) => {
      delete holes[item];
      return item;
    }),
    holes.findIndex((item: any) => item === undefined),
    holes.find((item: any) => item === undefined),
  ];
};

const failing = (items: any): unknown[] => [
  attempt(() =>
    items.map((item: any) => {
      if (item === 2) throw new RangeError(`stop at ${item}`);
      return item;
    }),
  ),
  attempt(() => items.nothing.map((item: any) => item)),
  attempt(() => items[0].map((item: any) => item)),
  attempt(() => items[0].reduce((sum: any, item: any) => sum + item, 0)),
  attempt(() => parsed("[]").reduce((sum: any, item: any) => sum + item)),
  attempt(() => parsed("[]").reduceRight((sum: any, item: any) => sum + item)),
  attempt(() => items.missing?.map((item: any) => item)),
  attempt(() => Object.freeze(parsed("[2, 1]")).sort((a: any, b: any) => a - b)),
];

const deep = (items: any, depth: number): number =>
  items.reduce((sum: number, item: any) => sum + item + (depth ? deep(items, depth - 1) : 0), 0);

const endless = (items: any): unknown => items.map((item: any) => endless([item]));

// What only looks like an array, or gives its functions to others.
const others = (): unknown[] => {
  const kept: any[] = [];
  const keeping: any = {
    map(visit: any) {
      kept.push(visit);
      return visit(5);
    },
    reduce: (visit: any, initial: any) => [visit(initial, 1), visit.name, visit.length],
  };
  const factor = parsed("7");
  const own = parsed("[1, 2]");
  own.map = (visit: any) => `own ${visit(1)}`;
  const items: any = Items.from(parsed("[1, 2]"));
  const typed: any = new Uint8Array([3, 1, 2]);
  const mapped = keeping.map((item: any) => item * factor);
  keeping.map(function Named(this: any, item: any) {
    if (new.target) this.item = "constructed";
    return item;
  });
  return [
    mapped,
    kept[0](6),
    kept[0] === kept[0],
    "prototype" in kept[0],
    new kept[1](1).item,
    kept[1].name,
    keeping.reduce((sum: any, item: any) => sum + item, 4),
    own.map((item: any) => item + factor),
    items.map((item: any) => item + factor),
    items.filter((item: any) => item > 1) instanceof Items,
    typed.map((item: any) => item * 100),
    typed.sort((a: any, b: any) => b - a),
    typed.reduce((sum: any, item: any) => sum + item, 0),
    attempt(() => (new Map() as any).map((item: any) => item)),
  ];
};

const tables = (): unknown[] => {
  const map: any = new Map<any, any>([["a", 1], ["b", 2]]);
  const set: any = new Set<any>([1, 2]);
  const seen: unknown[] = [];
  map.forEach((value: any, key: any, whole: any) => {
    seen.push(value, key, whole === map);
    if (key === "a") map.set("c", 3);
    if (key === "b") map.delete("a");
  });
  set.forEach((value: any, key: any, whole: any) => {
    seen.push(value, key, whole === set);
    if (value < 4) set.add(value + 1);
  });
  set.forEach = (visit: any) => seen.push("own", visit("x"));
  set.forEach((value: any) => value + value);
  return seen;
};

const sorted = (): unknown[] => {
  const items = parsed('[{ "k": 2, "n": "a" }, { "k": 1, "n": "b" }, { "k": 2, "n": "c" }, { "k": 1, "n": "d" }]');
  const same = items.sort((a: any, b: any) => a.k - b.k);
  const holes: any = [3, , 1, undefined, 2];
  return [
    same === items,
    items.map((item: any) => item.n).join(""),
    holes.sort((a: any, b: any) => a - b),
    parsed("[3, 1, 2]").sort((a: any, b: any) => a > b),
    parsed("[1]").sort(() => {
      throw new Error("not called");
    }),
  ];
};

export function main(): unknown[] {
  const scale: any = new Scale();
  return [
    all(parsed("[1, 2, 3]")),
    all(parsed("[]")),
    all(parsed('["b", null, "a"]')),
    all([1, , 2, undefined, 0]),
    scale.by(parsed("[1, 2]")),
    Scale.of(parsed("[1]")),
    captures(parsed("[1, 2, 3]")),
    changing(),
    failing(parsed("[1, 2, 3]")),
    deep(parsed("[1, 2]"), 6),
    attempt(() => endless(parsed("[1]"))),
    others(),
    tables(),
    sorted(),
  ];
}
