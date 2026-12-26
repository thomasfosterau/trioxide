// Static fields as TypeScript writes them for older targets: assignments after the class, or in
// blocks of it.
import { Counter, lowest } from './counter.js';

export class Level {
  declare static low: Level;
  declare static high: Level;
  declare static of: (rank: number) => Level;
  declare rank: number;

  constructor(rank: number) {
    this.rank = rank;
  }

  up(): Level {
    return new Level(this.rank + 1);
  }
}
Level.low = new Level(1);
Level.high = Level.low.up().up();
// The second one is an assignment like any other.
Level.high = Level.high.up();
Level.of = (rank) => new Level(rank);

class Sub extends Level {
  declare static extra: number;
  static {
    this.extra = Sub.low.rank + 1;
  }
  declare static of: () => Sub;
  static {
    this.of = () => new Sub();
  }

  constructor() {
    super(7);
  }
}

class Kinds {
  declare static all: number[];
  declare static size: number;
  static {
    this.all = [1, 2];
  }
  static {
    this.size = this.all.length;
  }

  first(): number {
    return Kinds.all[0]!;
  }
}

class Fixed {
  static get it(): number {
    return 1;
  }
}
class Loose extends Fixed {}
let problem = 'none';
try {
  (Loose as { it: number }).it = 2;
} catch (error) {
  problem = (error as Error).name;
}

export function main(): void {
  console.log(lowest(), Level.high.rank, Level.of(9).rank, Sub.extra, Sub.of().rank);
  console.log(Counter.make().id, Counter.make().id, Counter.count);
  // Assigning a function without a name gives it none.
  console.log([Level.of.name, Sub.of.name, Counter.Kind.name, Counter.make.name]);
  Kinds.size++;
  Kinds.all = [...Kinds.all.slice(1), 3];
  console.log(Kinds.all, Kinds.size, new Kinds().first(), problem);
}
