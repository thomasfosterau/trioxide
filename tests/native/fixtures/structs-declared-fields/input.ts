// The types that a class declares for its fields say what they hold, where untyped code could give
// them anything. The names are of no other program, as a test for `null` would count for all.
import { EventEmitter } from 'node:events';

interface Parcel {
  weightOf: number;
  labelOf: string;
}

class Depot extends EventEmitter {
  private weighed = 0;
  parcels = 0;
  latestLabel?: string;
  isHeavy = false;
  keeper: Keeper | undefined;
  remark: string | null = null;
  extent: number | string = 0;
  checkedCount = 0;
  #hidden = 1;
  constructor(
    readonly depotName: string,
    public heaviest: number,
  ) {
    super();
  }
  receive(parcel: Parcel): this {
    this.weighed += parcel.weightOf;
    this.latestLabel = parcel.labelOf;
    this.isHeavy = parcel.weightOf > this.heaviest;
    this.parcels++;
    this.#hidden *= parcel.weightOf;
    if (this.parcels % 2 === 0) this.emit('pair', this.parcels);
    return this;
  }
  give(keeper: Keeper): void {
    this.keeper = keeper;
    keeper.depots += 1;
  }
  describe(remark: string | null, extent: number | string): string {
    this.remark = remark;
    this.extent = extent;
    return `${this.depotName} ${this.remark} ${this.extent}`;
  }
  // It can hold `null`, whatever it is declared to.
  uncount(value: any): boolean {
    this.checkedCount = value;
    return this.checkedCount == null;
  }
  get average(): number {
    return this.weighed / this.parcels;
  }
  get hidden(): number {
    return this.#hidden;
  }
}

class Keeper {
  private readonly secret = 1;
  depots = 0;
  constructor(public title: string) {}
  reveal(): number {
    return this.secret + this.depots;
  }
}

// The class that extends it declares another type for a field of the same name.
class Crate {
  add(by: any): unknown {
    return by;
  }
}
class CountedCrate extends Crate {
  contained = 0;
  override add(by: any): unknown {
    return (this.contained += by);
  }
}
class NamedCrate extends Crate {
  contained = '';
  override add(by: any): unknown {
    return (this.contained += by);
  }
}

const write: any = (it: any, name: string, value: unknown) => {
  it[name] = value;
  return it[name];
};

export function main(): void {
  const seen: unknown[] = [];
  const depot = new Depot('north', 3);
  depot.on('pair', (count) => seen.push(count));
  depot.receive({ weightOf: 2.5, labelOf: 'a' }).receive({ weightOf: 4, labelOf: 'b' });
  const keeper = new Keeper('Ada');
  depot.give(keeper);
  console.log(depot.average, depot.latestLabel, depot.isHeavy, depot.parcels, depot.hidden, seen);
  console.log(depot.keeper?.title, keeper.reveal(), depot.describe(null, 'x'));
  console.log(depot.describe('n', 3), depot.uncount(null), depot.uncount(3), depot.checkedCount);

  console.log(write(depot, 'parcels', 7), write(depot, 'latestLabel', undefined));
  console.log(write(depot, 'heaviest', 1), write(depot, 'extent', 'wide'));
  depot.receive({ weightOf: 2, labelOf: 'c' });
  console.log(depot.parcels, depot.isHeavy, depot.latestLabel, Object.keys(depot).slice(3));
  console.log(write(depot, 'parcels', undefined), depot.parcels + 1, depot.parcels === undefined);

  const crates: Crate[] = [new CountedCrate(), new NamedCrate()];
  for (const crate of crates) console.log(crate.add(1), crate.add(2), crate);
  const untyped: any = crates[0];
  console.log(untyped.add(4), untyped['add']('5'));
}
