// Functions that use `this` or another instance hold the instance itself.
class Tally {
  total = 0;
  readonly #weights: number[] = [1, 2, 3];
  hooks: (() => number)[] = [];
  // A field that a function made before the constructor's body uses.
  readonly doubled = (): number => this.total * 2;

  add(by: number): this {
    this.#weights.forEach((weight) => {
      this.total += weight * by;
    });
    return this;
  }

  hook(): void {
    this.hooks.push(() => this.total, () => [1].map((one) => one + this.total)[0]!);
  }

  async later(by: number): Promise<number> {
    const add = async (): Promise<number> => {
      await null;
      this.total += by;
      return this.total;
    };
    return (await add()) + (await add());
  }

  *each(): Generator<number> {
    const read = (at: number): number => this.#weights[at]! + this.total;
    for (let at = 0; at < this.#weights.length; at++) yield read(at);
  }
}

class Scaled extends Tally {
  readonly scale: number;
  readonly scaled: () => number;
  constructor(scale: number) {
    const early = (): number => this.scale;
    super();
    this.scale = scale;
    this.scaled = () => this.total * early();
  }
  override add(by: number): this {
    [by, by].forEach((it) => super.add(it * this.scale));
    return this;
  }
}

class Link {
  next: Link | null = null;
  constructor(readonly name: string) {}
}

// The variable never changes, so the function holds what it is.
function named(link: Link, other: Link | null): () => string {
  const last = link.next;
  return () => `${link.name} ${last?.name ?? "none"} ${other === null ? "null" : other.name}`;
}

// This one changes, so the function has to see the change.
function changing(): string[] {
  let link: Link | null = new Link("first");
  const seen: string[] = [];
  const note = (): void => {
    seen.push(link === null ? "nothing" : link.name);
  };
  note();
  link = new Link("second");
  note();
  link = null;
  note();
  return seen;
}

// A function can run before the variable that it uses has a value.
function early(): string {
  const read = (): string => link.name;
  let out: string;
  try {
    out = read();
  } catch (error) {
    out = (error as Error).name;
  }
  const link = new Link("late");
  return `${out} ${read()}`;
}

function perIteration(): string {
  const reads: (() => string)[] = [];
  for (const name of ["a", "b", "c"]) {
    const link = new Link(name);
    link.next = new Link(`${name}'`);
    reads.push(() => link.name + link.next!.name);
  }
  return reads.map((read) => read()).join(" ");
}

export async function main(): Promise<void> {
  const out: string[] = [];
  const tally = new Tally().add(2);
  tally.hook();
  out.push(`${tally.total} ${tally.doubled()} ${tally.hooks.map((hook) => hook()).join()}`);
  tally.add(1);
  out.push(`${tally.hooks.map((hook) => hook()).join()} ${await tally.later(5)}`);
  out.push([...tally.each()].join());
  const scaled = new Scaled(3).add(1);
  out.push(`${scaled.total} ${scaled.scaled()} ${scaled.doubled()}`);
  const link = new Link("one");
  link.next = new Link("two");
  const read = named(link, null);
  link.next = null;
  out.push(read(), named(link, link)());
  out.push(changing().join(), early(), perIteration());
  console.log(out.join("\n"));
}
