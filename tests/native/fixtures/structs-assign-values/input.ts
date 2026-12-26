// What `Object.assign` returns, used as a value.

class Vec {
  constructor(
    public x: number,
    public y: number,
  ) {}
  clone(): Vec {
    return new Vec(this.x, this.y);
  }
  with(changes: Partial<Vec>): Vec {
    return Object.assign(this.clone(), changes);
  }
  move(by: { x: number; y: number }): this {
    return Object.assign(this, by);
  }
  show(): string {
    return `(${this.x}, ${this.y})`;
  }
}

class Account {
  owner = "nobody";
  limit = 10;
  home: Vec | undefined = undefined;
  static of(values?: { owner?: string; limit?: number; home?: Vec }): Account {
    const account = Object.assign(new Account(), values);
    return account;
  }
  describe(): string {
    return `${this.owner} ${this.limit} ${this.home?.show() ?? "nowhere"}`;
  }
}

type Settings = { depth: number; label: string };

function settings(changes: Partial<Settings>): Settings {
  const defaults: Settings = { depth: 1, label: "plain" };
  return Object.assign(defaults, changes);
}

let order = "";

function target(): Vec {
  order += "target ";
  return new Vec(1, 2);
}

function source(): { y: number } {
  order += "source ";
  return { y: 9 };
}

function keep(list: Vec[], it: Vec): number {
  return list.push(it);
}

export function main(): string[] {
  const out: string[] = [];
  let v = new Vec(0, 0);
  for (let i = 0; i < 5; i++) v = v.with({ y: v.y + i }).with({ x: i });
  out.push(v.show());
  const same = new Vec(3, 4);
  out.push(String(Object.assign(same, { x: 5 }) === same), same.show());
  out.push(same.move({ x: 6, y: 7 }).with({}).show());
  out.push(Object.assign(new Vec(1, 1), { x: 8 }).show());
  out.push(String(Object.assign(new Vec(1, 1), new Vec(2, 3)).x));
  out.push(Account.of().describe());
  out.push(Account.of({ owner: "Ada" }).describe());
  out.push(Account.of({ limit: 3, home: v }).describe());
  out.push(JSON.stringify(settings({})), JSON.stringify(settings({ depth: 4 })));
  out.push(Object.assign(target(), source()).show(), order);
  const list: Vec[] = [];
  keep(list, Object.assign(new Vec(0, 1), { x: 2 }));
  out.push(list.map((it) => it.show()).join());
  const either = out.length > 3 ? Object.assign(same, { y: 0 }) : undefined;
  out.push(either?.show() ?? "none");
  return out;
}
