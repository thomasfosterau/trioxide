// Objects that get a property after their literal made them are still written in order.
interface Message {
  id: number;
  name: string;
  scores: number[];
  nested?: { ok: boolean; note: string };
}

const make = (id: number): Message => {
  const message: Message = { id, name: `m${id}`, scores: Array.from({ length: id }, (_, i) => i * id) };
  if (id % 2) message.nested = { ok: id % 3 === 0, note: "odd" };
  return message;
};

function all(count: number): Message[] {
  const out: Message[] = [];
  for (let i = 0; i < count; i++) out.push(make(i));
  out.push({ id: -1, name: "last", scores: [], nested: { ok: true, note: "" } });
  return out;
}

// One literal has the property in the middle, and other objects get it last.
interface Mixed {
  a: number;
  b?: string;
  c: number;
}
const mixed = (isFirst: boolean): Mixed => {
  if (isFirst) return { a: 1, b: "first", c: 2 };
  const it: Mixed = { a: 3, c: 4 };
  it.b = "late";
  return it;
};

// Two can be added in any order.
interface Two {
  id: number;
  x?: number;
  y?: number;
}
const two = (isFirst: boolean): Two => {
  const it: Two = { id: 0 };
  if (isFirst) it.x = 1;
  it.y = 2;
  if (!isFirst) it.x = 3;
  return it;
};

// Copies keep the order.
const copied = (id: number): string => {
  const message = { ...make(id), extra: id };
  return JSON.stringify(message) + Object.keys(message).join();
};

export function main(): void {
  console.log(JSON.stringify(all(4)));
  console.log(JSON.stringify(all(2), null, 1));
  console.log(JSON.stringify([mixed(true), mixed(false)]), JSON.stringify([two(true), two(false)]));
  console.log(copied(1), copied(2));
  const first = make(3);
  first.nested = undefined;
  console.log(JSON.stringify(first), JSON.stringify(make(3).nested));
}
