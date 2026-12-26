// Fields that only methods assign: `declare` leaves no trace of them in the class.

abstract class Removable {
  declare keepFor: number;
  declare timer?: string;

  protected update(keepFor: number | undefined): void {
    this.keepFor = Math.max(this.keepFor || 0, keepFor ?? 5);
  }
  schedule(): void {
    this.clear();
    if (this.keepFor < 10) this.timer = `in ${this.keepFor}`;
  }
  clear(): void {
    if (this.timer !== undefined) {
      this.timer = undefined;
      this.count ??= 0;
      this.count++;
    }
  }
  declare count?: number;
  abstract remove(): string;
}

class Query extends Removable {
  declare state: { data?: string; updates: number };
  declare observers: Query[];
  constructor(readonly key: string, keepFor?: number) {
    super();
    this.setOptions(keepFor);
    this.observers = [];
    this.state = { updates: 0 };
  }
  setOptions(keepFor?: number): void {
    // The first time, nothing has assigned `state` yet.
    if (this.state && this.state.data === undefined) this.state = { data: this.key, updates: this.state.updates + 1 };
    this.update(keepFor);
  }
  observe(other: Query): number {
    return this.observers.push(other);
  }
  override remove(): string {
    return `${this.key} ${this.keepFor} ${this.timer} ${this.count} ${this.state.data} ${this.state.updates}`;
  }
}

class Mutation extends Removable {
  declare label: string;
  rename(label: string): this {
    this.label = label;
    return this;
  }
  override remove(): string {
    return `${this.label} ${this.keepFor} ${typeof this.keepFor}`;
  }
}

// Asked for its properties, so it has an object: this one is only there once it is assigned.
class Asked {
  declare late: number;
  assign(): void {
    this.late = 1;
  }
}

// Its fields call its methods and give it to functions while it is made.
class Prepared {
  declare late?: number;
  first = this.prepare(2);
  second = doubled(1, this);
  prepare(by: number): number {
    this.late = 5 * by;
    return by;
  }
}

function doubled(plus: number, of: Prepared): number {
  return (of.late ?? 0) * 2 + plus;
}

export function main(): void {
  const prepared = new Prepared();
  console.log(prepared.first, prepared.second, prepared.late);

  const query = new Query("a");
  console.log(query.remove());
  query.schedule();
  query.schedule();
  console.log(query.remove(), query.observe(new Query("b", 20)), query.observers[0].remove());
  query.setOptions(7);
  query.setOptions(30);
  query.schedule();
  console.log(query.remove());
  const mutation = new Mutation();
  console.log(mutation.remove(), mutation.rename("m").remove());
  const removables: Removable[] = [query, mutation];
  console.log(removables.map((it) => it.remove()).join("; "));

  const asked = new Asked();
  console.log("late" in asked, Object.keys(asked));
  asked.assign();
  console.log("late" in asked, asked);
}
