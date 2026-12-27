// What takes one value or an array of them, all of them instances of one class.
type Many<T> = T | T[];

class Rule {
  constructor(
    readonly name: string,
    readonly weight: number,
  ) {}
  score(n: number) {
    return this.weight * n;
  }
}

function toArray<T>(value: Many<T>): T[] {
  return Array.isArray(value) ? value : [value];
}

class Engine {
  private rules: Rule[] = [];
  use(rules: Many<Rule>) {
    this.rules.push(...toArray(rules));
    return this;
  }
  add(rules: Many<Rule>) {
    if (Array.isArray(rules)) for (const it of rules) this.rules.push(it);
    else this.rules.push(rules);
    return this;
  }
  total() {
    return this.rules.reduce((sum, it) => sum + it.score(2), 0);
  }
}

export function main() {
  const engine = new Engine().use(new Rule("a", 1)).use([new Rule("b", 2), new Rule("c", 3)]);
  engine.add(new Rule("d", 4)).add([new Rule("e", 5)]);
  console.log(engine.total());
}
