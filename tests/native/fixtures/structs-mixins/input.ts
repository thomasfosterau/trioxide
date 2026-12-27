// Unusual uses of functions that make a class of the one they are given.
import { Counted, Tagged as Marked } from "./mixins.js";

type Constructor<T = object> = new (...args: any[]) => T;

const log: string[] = [];
class Thing {
  constructor(
    readonly id: number,
    readonly kind = "thing",
  ) {
    log.push(`Thing ${id} ${kind}`);
  }
  label() {
    return `${this.kind} ${this.id}`;
  }
}
function Logged<B extends Constructor<Thing>>(Base: B) {
  return class extends Base {
    #reads = 0;
    static made = 0;
    static note() {
      return `made ${this.made}`;
    }
    constructor(...args: any[]) {
      super(...args);
      log.push(`Logged ${this.id}`);
    }
    get reads() {
      return this.#reads;
    }
    override label() {
      this.#reads++;
      return `<${super.label()}>`;
    }
  };
}
// It has more than a class in it.
function Late<B extends Constructor>(Base: B) {
  log.push("Late");
  return class extends Base {
    late = true;
  };
}
// Its class has a name that its own code uses.
function Chained<B extends Constructor>(Base: B) {
  return class Chain extends Base {
    next: object | undefined;
    link() {
      this.next = new Chain(1);
      return this.next instanceof Chain;
    }
  };
}
// Which class it extends is not known.
function Either<B extends Constructor>(Base: B, Other: B) {
  return class extends (log.length > 100 ? Other : Base) {
    either = 1;
  };
}

class One extends Logged(Thing) {}
class Two extends Logged(Marked(Thing)) {
  override label() {
    return `two ${super.label()}`;
  }
}
export class Three extends Late(Counted(Thing)) {}
class Four extends Counted(Thing) {}
class Five extends Chained(Thing) {}
class Six extends Either(Thing, Four) {}
class Shown extends Logged(Thing) {}
// Each call makes a class of its own.
class Again extends Logged(Thing) {}

export function main() {
  const one = new One(1);
  const two = new Two(2, "other");
  console.log(one.label(), one.label(), one.reads, two.label(), two.tag, two.reads);
  console.log(one, two);
  One.made = 5;
  console.log(One.note(), Again.note(), new Again(3) instanceof One, one instanceof Thing);
  const three = new Three(4);
  const four = new Four(5);
  console.log(three.late, three.number, four.number, Object.keys(three).join());
  console.log(new Five(6).link(), new Six(7).either, one.constructor.name, two.constructor === Two);
  console.log(Shown.name, [Shown].length, JSON.stringify(new Shown(8)));
  console.log(log.join("; "));
}
