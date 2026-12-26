// Constants that functions could read before their declaration, which throws. They hold
// instances after it, whether a call, a literal or a destructured object gives them those.

interface Item {
  value: number;
  next: Item | undefined;
}

interface Hooks {
  removed(item: Item): void;
}

interface List {
  push(value: number): Item;
  drop(item: Item): Item | undefined;
}

function createList(hooks: Hooks): List {
  let last: Item | undefined;
  return {
    push(value) {
      last = { value, next: last };
      return last;
    },
    drop(item) {
      hooks.removed(item);
      return item.next;
    },
  };
}

const removed: number[] = [];

const { push, drop } = createList({
  removed(item) {
    removed.push(item.value);
    if (item.value === 3) dropAll(item.next);
  },
});

function dropAll(item: Item | undefined): void {
  while (item !== undefined) item = drop(item);
}

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function make(value: number): Item {
  return { value, next: undefined };
}
function find(value: number): Item | undefined {
  return value > 0 ? make(value) : undefined;
}

const early = [
  attempt(() => first.value),
  attempt(() => maybe?.value),
  attempt(() => count + 1),
  attempt(() => name),
  attempt(() => either),
];
const readFirst = (): number => first.value;
const first = make(5);
const maybe = find(-1);
const { count, name } = { count: 2, name: "a name" };
const either = removed.length > 100 ? make(1) : "neither";

export function main(): string {
  push(1);
  push(2);
  push(3);
  dropAll(push(4));
  const late = [
    readFirst(),
    attempt(() => maybe?.value),
    attempt(() => count + 1),
    attempt(() => name),
    attempt(() => either),
  ];
  return [...early, ...late, removed.join()].join("\n");
}
