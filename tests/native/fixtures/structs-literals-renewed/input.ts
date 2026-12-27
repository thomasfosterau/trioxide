// Copies of lists and dictionaries of which only one is used afterwards, and those that both are.
type Item = { id: number; text: string };

const words = ["b", "a", "c", "a", "b", "a"];

let all: string[] = [];
let index: Record<string, number> = {};

function remember(word: string): number {
  all = [...all, word, `${word}!`];
  index = { ...index, [word]: all.length };
  return all.length;
}

class Store {
  private items: Item[] = [];
  #names: Record<string, string> = {};
  next = 1;
  seen: Item[][] = [];

  add(text: string) {
    this.items = [...this.items, { id: this.next++, text }];
    this.#names = { ...this.#names, [text]: `item ${this.next}` };
  }

  addAndKeep(text: string) {
    this.seen.push(this.items);
    this.items = [...this.items, { id: 0, text }];
  }

  /** The new element is made while the old list is changed. */
  addLate(text: string) {
    this.items = [...this.items, this.make(text)];
  }

  private make(text: string): Item {
    this.items.push({ id: -1, text: "lost" });
    return { id: -2, text };
  }

  print() {
    console.log(this.items.map((it) => `${it.id}${it.text}`).join(), this.#names, this.seen.map((it) => it.length));
  }
}

function count(list: string[]): Record<string, number> {
  return list.reduce<Record<string, number>>((sums, it) => ({ ...sums, [it]: (sums[it] ?? 0) + 1 }), {});
}

function lengths(list: string[]): number[] {
  return list.reduce<number[]>((found, it) => [...found, it.length + found.length, found[0] ?? 7], []);
}

function flat(lists: number[][]): number[] {
  return lists.reduce<number[]>((found, it) => [...found, ...it], []);
}

function steps(size: number): number[][] {
  const states: number[][] = [];
  let state: number[] = [];
  for (let i = 0; i < size; i++) {
    state = [...state, i];
    if (i % 2) states.push(state);
  }
  return states;
}

// What the caller has must stay as it is.
const added = (list: number[], value: number) => [...list, value];
const named = (names: Record<string, number>, name: string) => ({ ...names, [name]: 1 });

function failing(list: string[], fail: () => string): string[] {
  let copy = [...list];
  try {
    copy = [...copy, "first", fail()];
  } catch {
    copy = [...copy, "caught"];
  }
  return copy;
}

function itself() {
  let lists: unknown[] = [1];
  lists = [...lists, lists];
  const inner = lists[1] as unknown[];
  let whole: Record<string, unknown> = { a: 1 };
  whole = { ...whole, whole };
  return [lists.length, inner.length, Object.keys(whole).length, Object.keys(whole.whole as object).length].join();
}

function changing(): string {
  let list = [1, 2, 3];
  list = [...list, list.pop()!, list.length];
  let holes = new Array<number>(2);
  holes = [...holes, 1];
  let names: Record<string, number> = { b: 1, 1: 2 };
  const before = names;
  names = { ...names, b: 3, 0: 4 };
  names = { ...names, z: names.b! + 1 };
  return JSON.stringify([list, 0 in holes, holes.length, names, before]);
}

export function main() {
  console.log(words.map(remember), all, index);
  const store = new Store();
  for (const it of words.slice(0, 3)) store.add(it);
  store.print();
  store.addAndKeep("kept");
  store.addAndKeep("again");
  store.addLate("late");
  store.print();
  console.log(count(words), lengths(words), flat([[1], [], [2, 3]]), steps(6));
  const start = [1, 2];
  const names = { a: 0 } as Record<string, number>;
  console.log(added(start, 3), added(start, 4), start, named(names, "b"), named(names, "c"), names);
  console.log(failing(["x"], () => { throw new Error("no"); }), failing(["x"], () => "second"));
  console.log(itself(), changing());
  for (const it of start) all = [...all, String(it)];
  all.forEach((it, i) => { if (i < 2) all = [...all, it]; });
  console.log(all.length, all.at(-1));
}
