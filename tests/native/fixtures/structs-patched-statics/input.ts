// Classes with static members that the program also uses as values.
class Sub {
  static EMPTY = (() => { const it = new Sub(7); it.closed = true; return it; })();
  static readonly tag = "sub";
  static of(n: number): Sub { return new Sub(n); }
  closed = false;
  constructor(readonly n: number) {}
  get(): number { return this.closed ? -1 : this.n; }
}
class More extends Sub { static override of(n: number): More { return new More(n * 2); } static own = 5; more = 1; }
function make(kind: typeof Sub, n: number): Sub { return kind.of(n); }
function construct(kind: new (n: number) => Sub, n: number): number { return new kind(n).get(); }
export function main(): void {
  let sum = Sub.EMPTY.get() + Sub.of(3).get();
  for (const kind of [Sub, More]) sum += make(kind, 4).get() + construct(kind, 5) + kind.EMPTY.n + kind.tag.length;
  console.log(sum, Object.keys(Sub).join(), Object.keys(More).join(), Sub === (Sub.EMPTY as any).constructor);
  const any: any = More;
  console.log(any.own, any.tag, any.EMPTY === Sub.EMPTY, any.of(2).get(), any.of.name, any.name, Object.getOwnPropertyNames(any).sort().join());
  console.log(JSON.stringify({ ...any }), JSON.stringify(Object.assign({}, Sub)));
}
