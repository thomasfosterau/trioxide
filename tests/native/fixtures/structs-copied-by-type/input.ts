// Functions and methods whose parameters are declared to be of any type, called with several.

interface User {
  id: number;
  name: string;
}

interface Order {
  id: number;
  lines: number[];
  user: User;
}

function text(value: unknown): string {
  return `${typeof value}${Array.isArray(value) ? value.length : ""}${JSON.stringify(value)}`;
}

function size(values: Record<string, unknown>): number {
  return Object.keys(values).length + JSON.stringify(values).length;
}

function pick(value: any, depth = 0): any {
  return depth > 2 || value === null || typeof value !== "object" ? value : pick(value.id, depth + 1);
}

class Reply {
  status = 200;
  private parts: string[] = [];

  send(data: unknown): this {
    this.parts.push(JSON.stringify(data));
    return this;
  }

  same(a: any, b: any): boolean {
    return a === b || a?.id === b?.id;
  }

  read(): string {
    return `${this.status} ${this.parts.join(", ")}`;
  }
}

function log(name: string, ...values: unknown[]): string {
  return `${name}: ${values.map((it) => JSON.stringify(it)).join(" ")}`;
}

export function main() {
  const lines: unknown[] = [];
  const user: User = { id: 1, name: "Ada" };
  const users: User[] = [user, { id: 2, name: "Bob" }];
  const order: Order = { id: 7, lines: [1, 2.5], user };
  let total = 0;
  for (const it of users) total += it.id + it.name.length;
  for (const it of order.lines) total += it;
  lines.push(total);
  lines.push(text(user), text(users), text(order), text(1), text("a"), text(null), text(undefined), text([1, 2]));
  lines.push(size({ user }), size({ order, total }), size({}));
  lines.push(pick(user), pick(order), pick(3), pick(null), pick(users));
  const reply = new Reply();
  lines.push(reply.send(user).send(users).send(order).send("text").send(5).read());
  lines.push(reply.same(user, users[0]), reply.same(user, order), reply.same(1, 1), reply.same(null, user));
  lines.push(log("all", user, users, order, 1), log("none"), log("one", [order]));
  user.name = "changed";
  lines.push(text(users), order.user.name);
  return lines;
}
