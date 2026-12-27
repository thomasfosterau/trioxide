// Typed Dates of a program that changes what Dates do.

function time(d: Date): number {
  return d.getTime() + 1;
}

export function main() {
  const date = new Date(41);
  console.log(time(date), date < new Date(42));

  const { getTime, valueOf } = Date.prototype;
  Date.prototype.getTime = function () {
    return getTime.call(this) * 2;
  };
  console.log(time(date), date < new Date(42), date.valueOf());
  Date.prototype.valueOf = () => 1;
  console.log(date < new Date(42), date <= new Date(42), +date);
  Date.prototype.getTime = getTime;
  Date.prototype.valueOf = valueOf;
  console.log(time(date), date < new Date(42));

  const convert = Date.prototype[Symbol.toPrimitive];
  Object.defineProperty(Date.prototype, Symbol.toPrimitive, { value: () => 9, configurable: true });
  console.log(date < new Date(42), +date);
  Object.defineProperty(Date.prototype, Symbol.toPrimitive, { value: convert, configurable: true });
  console.log(date < new Date(42), +date);

  const RealDate = Date;
  class FakeDate extends RealDate {
    constructor(value?: number) {
      super((value ?? 0) + 1000);
    }
  }
  globalThis.Date = FakeDate as DateConstructor;
  console.log(time(new Date(1)), new Date(1) instanceof RealDate);
  globalThis.Date = RealDate;
  console.log(time(new Date(1)));
}
