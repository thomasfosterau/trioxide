// The calculated names here are ones that classes have.
function wrap(name: string, theClass: new (...args: any[]) => object, by: number) {
  const key = 're' + name;
  const before = (theClass.prototype as any)[key];
  (theClass.prototype as any)[key] = function (this: unknown) {
    return before.call(this) * by;
  };
}

class Cell {
  reads = 0;

  report() {
    this.reads++;
    return this.reads;
  }
}

class Other {
  count = 1;

  reset() {
    this.count = 0;
    return 1;
  }
}

function assign(it: any, name: string, value: unknown) {
  it[`co${name}`] = value;
}

wrap('port', Cell, 10);

export function main() {
  const cell = new Cell();
  const other = new Other();
  const seen: unknown[] = [cell.report(), cell.report(), cell.reads];
  assign(other, 'unt', 7);
  seen.push(other.count, other.reset(), other.count);
  assign(other, 'lor', 'red');
  seen.push(Object.keys(other), JSON.stringify(other));
  console.log(seen);
}
