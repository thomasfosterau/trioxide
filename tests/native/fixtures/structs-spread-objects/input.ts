// Object literals that spread others.

interface Todo {
  readonly id: number;
  readonly title: string;
  readonly done: boolean;
}
interface State {
  readonly todos: readonly Todo[];
  readonly next: number;
}
type Action =
  | { type: 'add'; title: string }
  | { type: 'toggle'; id: number }
  | { type: 'remove'; id: number };

function reduce(state: State, action: Action): State {
  switch (action.type) {
    case 'add': {
      const todo = { id: state.next, title: action.title, done: false };
      return { ...state, todos: [...state.todos, todo], next: state.next + 1 };
    }
    case 'toggle':
      return {
        ...state,
        todos: state.todos.map((it) => (it.id === action.id ? { ...it, done: !it.done } : it)),
      };
    case 'remove':
      return { ...state, todos: state.todos.filter(({ id }) => id !== action.id) };
  }
}

interface Options {
  width?: number;
  height?: number;
  title?: string;
}

// Which properties the options have decides what this gives.
function withDefaults(options: Options): Options {
  return { width: 80, height: 24, title: 'none', ...options };
}

function copied(point: { x: number; y: number } | undefined): { x?: number; y?: number } {
  return { ...point };
}

export function main() {
  const lines: string[] = [];
  const log = (...values: unknown[]) => {
    lines.push(values.map(String).join(' '));
  };

  let state: State = { todos: [], next: 1 };
  const first = state;
  for (const title of ['a', 'b', 'c']) state = reduce(state, { type: 'add', title });
  const before = state;
  state = reduce(state, { type: 'toggle', id: 2 });
  state = reduce(state, { type: 'remove', id: 1 });
  log(first.todos.length, first.next, before.todos.length, state.next);
  for (const { id, title, done } of state.todos) log(id, title, done);
  log(before.todos[1].done, before.todos[2] === state.todos[1], before.todos[1] === state.todos[0]);

  const given = withDefaults({ width: 100, title: undefined });
  log(given.width, given.height, given.title);
  log(withDefaults({}).height, withDefaults({ height: undefined }).height);

  const one = copied({ x: 1, y: 2 });
  const none = copied(undefined);
  log(one.x, one.y, none.x, none.y);

  // Later parts win, and all are evaluated in order.
  const order: string[] = [];
  const note = (name: string, value: number): number => {
    order.push(name);
    return value;
  };
  const base = { a: note('a', 1), b: note('b', 2) };
  const mixed = { b: note('c', 3), ...base, a: note('d', 4), c: note('e', (base.a = 9)) };
  log(mixed.a, mixed.b, mixed.c, base.a, order.join(''));
  const read = { ...base, b: (base.a = 5) };
  log(read.a, read.b, base.a);
  const both = { ...{ a: 1, b: 2 }, ...{ b: 3, c: 4 }, d: 5 };
  log(both.a, both.b, both.c, both.d);
  const same = { ...base };
  same.b = 7;
  log(base.b, same.b, same === base);

  // These stay objects.
  const shown = { ...base, extra: [1, 2] };
  log(JSON.stringify(shown), Object.keys({ ...shown, more: 1 }).join());
  const text: Record<string, unknown> = { ...'hi', ...[3, 4, 5] };
  log(JSON.stringify(text));
  return lines.join('\n');
}
