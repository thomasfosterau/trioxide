// States that are replaced, with dictionaries that are copied without an entry.

interface Item {
  id: string;
  qty: number;
}

interface State {
  items: Record<string, Item>;
  count: number;
}

type Action =
  | { type: "add"; item: Item }
  | { type: "remove"; id: string }
  | { type: "set"; id: string; qty: number };

function reduce(state: State, action: Action): State {
  switch (action.type) {
    case "add":
      return {
        items: { ...state.items, [action.item.id]: action.item },
        count: state.count + 1,
      };
    case "remove": {
      const { [action.id]: _, ...items } = state.items;
      return { items, count: state.count - 1 };
    }
    case "set":
      return {
        ...state,
        items: { ...state.items, [action.id]: { id: action.id, qty: action.qty } },
      };
  }
}

function take(items: Record<string, Item>, id: string): [Item | undefined, Record<string, Item>] {
  const { [id]: taken, ...others } = items;
  return [taken, others];
}

export function main() {
  let state: State = { items: {}, count: 0 };
  for (const id of ["a", "b", "c", "10", "2"]) {
    state = reduce(state, { type: "add", item: { id, qty: 1 } });
  }
  const before = state;
  state = reduce(state, { type: "remove", id: "b" });
  state = reduce(state, { type: "set", id: "c", qty: 7 });
  state = reduce(state, { type: "remove", id: "none" });
  console.log(state, Object.keys(before.items), JSON.stringify(state));
  const { ["a"]: a, ["2"]: two, ...rest } = state.items;
  console.log(Object.keys(rest), Object.keys(state.items).length);
  const [taken, others] = take(state.items, "c");
  console.log(taken?.qty, Object.keys(others), take(others, "c")[0]);
}
