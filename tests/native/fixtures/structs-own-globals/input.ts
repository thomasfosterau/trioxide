// A global of the program's own changes none of the language's, so classes stay structs.

declare global {
  var __OWN_CACHE__: Map<string, Wide> | undefined;
}

class Wide {
  id: number;
  declare a?: number;
  declare b?: string;
  declare c?: number;
  declare d?: string;
  declare e?: number;
  declare f?: string;
  declare g?: number;
  declare h?: string;
  declare i?: number;
  declare j?: string;
  declare k?: number;
  declare l?: string;
  declare m?: number;
  declare n?: string;
  declare o?: number;
  declare p?: string;
  declare q?: number;
  declare r?: string;
  declare s?: number;

  constructor(id: number) {
    this.id = id;
  }

  // The last ones first, so that their order is told apart from that of the declarations.
  fill(): this {
    this.s = 19;
    this.r = 'r';
    this.q = 17;
    this.p = 'p';
    this.o = 15;
    this.n = 'n';
    this.m = 13;
    this.l = 'l';
    this.k = 11;
    this.j = 'j';
    this.i = 9;
    this.h = 'h';
    this.g = 7;
    this.f = 'f';
    this.e = 5;
    this.d = 'd';
    this.c = 3;
    this.b = 'b';
    this.a = 1;
    return this;
  }

  sum(): number {
    return (this.a ?? 0) + (this.g ?? 0) + (this.s ?? 0) + this.id;
  }
}

class Point {
  constructor(public x: number, public y: number) {}
  length(): number {
    return Math.hypot(this.x, this.y);
  }
}

function describe(value: any): string {
  return `${Object.keys(value).join('')} ${JSON.stringify(value)} ${value.s} ${value.q}`;
}

function bare(): Record<string, unknown> {
  return Object.setPrototypeOf({ kept: 1 }, null);
}

export function main() {
  globalThis.__OWN_CACHE__ = new Map();
  (globalThis as any)['__OWN_COUNT__'] = 1;
  const cache = globalThis.__OWN_CACHE__!;
  const wide = new Wide(1);
  console.log(wide.sum(), describe(wide));
  wide.fill();
  cache.set('wide', wide);
  console.log(wide.sum(), describe(wide), cache.get('wide') === wide);
  const half = new Wide(2);
  half.r = 'only';
  half.a = 4;
  console.log(half.sum(), describe(half), (globalThis as any).__OWN_COUNT__);

  const made: unknown[] = [3, 6].map((it) => new Point(it, it + 1));
  made.push('other');
  console.log(made, new Point(3, 4).length());
  for (const it of made) {
    if (it instanceof Point) console.log(it.length().toFixed(3));
  }

  const record = bare();
  console.log(Object.getPrototypeOf(record) === null, Object.keys(record), 'toString' in record);
  delete globalThis.__OWN_CACHE__;
  console.log(typeof globalThis.__OWN_CACHE__);
}
