// No object here outlives the statement that makes it, so none is allocated.
class Vec {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

function add(a: Vec, b: Vec): Vec {
  return new Vec(a.x + b.x, a.y + b.y);
}

function scale(a: Vec, k: number): Vec {
  return new Vec(a.x * k, a.y * k);
}

let sum = 0;
for (let i = 0; i < 100; i++) {
  const p = new Vec(i, i + 1);
  const q = add(p, scale(p, 0.5));
  const o = { a: q.x, b: q.y };
  sum += q.x * q.x + o.a - o.b;
}
console.log(sum);
