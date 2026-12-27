// Arrays that only the function which makes them uses.
interface Point {
  x: number;
  y: number;
}

class Node {
  next: Node | undefined;
  constructor(public name: string) {}
}

function balanced(text: string): boolean {
  const open: string[] = [];
  for (const c of text) {
    if (c === "(" || c === "[") open.push(c);
    else if (c === ")" && open.pop() !== "(") return false;
    else if (c === "]" && open.pop() !== "[") return false;
  }
  return open.length === 0;
}

function calculate(code: number[]): number {
  const stack: number[] = [];
  for (const op of code) {
    if (op >= 0) stack.push(op);
    else if (op === -1) stack.push(stack.pop()! + stack.pop()!);
    else stack.push(stack.pop()! * stack.pop()!);
  }
  return stack[0]!;
}

function counts(text: string): string {
  const found = [0, 0, 0];
  for (const c of text) {
    const kind = c === "a" ? 0 : c === "b" ? 1 : 2;
    found[kind] = found[kind]! + 1;
    found[kind]! += 1;
  }
  return found.join("/");
}

function holes(): string {
  const list: (number | undefined)[] = [1];
  list[3] = 4;
  const before = list.length;
  const missing = list[2];
  list[40000] = 5;
  const last = list.pop();
  const length = list.length;
  const added = list.push(6, 7);
  const first = list.shift();
  return [before, missing, last, length, added, first, list[2], list[-1], list.length].join();
}

function points(count: number): number {
  const all: Point[] = [];
  for (let i = 0; i < count; i++) all.push({ x: i, y: i * i });
  let sum = 0;
  for (let i = 0; i < all.length; i++) sum += all[i]!.x * all[i]!.y;
  all[0]!.x = 7;
  return sum + all[0]!.x + all.shift()!.x;
}

/** The nodes refer to each other, and the array is dropped with them. */
function cycle(names: string[]): string {
  const nodes: Node[] = [];
  for (const name of names) {
    const node = new Node(name);
    nodes.push(node);
    if (nodes.length > 1) nodes[nodes.length - 2]!.next = node;
  }
  nodes[nodes.length - 1]!.next = nodes[0];
  let at: Node | undefined = nodes[1];
  let text = "";
  for (let i = 0; i < 5 && at; i++, at = at.next) text += at.name;
  return text;
}

/** One long chain for each list, which mustn't overflow the stack when that is dropped. */
function chain(length: number): number {
  const ends: Node[] = [];
  let first = new Node("end");
  for (let i = 0; i < length; i++) {
    const node = new Node("");
    node.next = first;
    first = node;
  }
  ends.push(first);
  return ends.length;
}

function lines(words: string[], width: number): string {
  const out: string[] = [];
  let line = "";
  for (const word of words) {
    if (line.length + word.length > width) {
      out.push(line);
      line = "";
    }
    line += line ? ` ${word}` : word;
  }
  if (line) out.push(line);
  return out.join("\n");
}

/** These leave the function or are used by others, so they stay on the heap. */
function kept(count: number): number[] {
  const list: number[] = [];
  for (let i = 0; i < count; i++) list.push(i);
  return list;
}

function captured(count: number): number {
  const list: number[] = [];
  const add = (it: number) => list.push(it);
  for (let i = 0; i < count; i++) add(i);
  return list.length;
}

async function waits(names: string[]): Promise<string> {
  const nodes: Node[] = [];
  for (const name of names) {
    nodes.push(new Node(name));
    await null;
  }
  return nodes[0]!.name + nodes.length;
}

function* yields(): Generator<number> {
  const list: number[] = [];
  for (let i = 0; i < 3; i++) {
    list.push(i * i);
    yield list[i]! + list.length;
  }
}

/** The index is read before the array changes, and the value is assigned after that. */
function order(): string {
  const list = [1, 2, 3];
  let i = 0;
  list[i++] = list.push(9) + list[i]!;
  list[i] = list.pop()! + list.length;
  return list.join("-");
}

function thrown(): string {
  const list: string[] = ["a"];
  try {
    list.push("b");
    if (list.length > 1) throw new Error("full");
    list.push("c");
  } catch {
    list.push("d");
  }
  return list.join("");
}

export async function main(): Promise<void> {
  console.log(balanced("([()])"), balanced("([)]"), balanced("("), balanced(")"));
  console.log(calculate([1, 2, -1, 3, -2, 4, 5, -1, -2]), counts("abcab"), holes());
  console.log(points(5), cycle(["a", "b", "c"]), chain(200_000));
  console.log(lines("the quick brown fox jumps over the lazy dog".split(" "), 12));
  console.log(kept(3), captured(4), await waits(["x", "y"]), [...yields()]);
  console.log(order(), thrown());
}
