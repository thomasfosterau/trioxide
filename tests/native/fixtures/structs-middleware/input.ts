// A store in the style of Redux: reducers, middleware that `map` makes, selectors that remember.
interface Line { itemId: number; quantity: number }
interface Cart { lines: Record<string, Line>; coupon: string | null }
interface State { cart: Cart; filter: string }
type Action =
  | { type: 'add'; itemId: number; quantity?: number }
  | { type: 'remove'; itemId: number }
  | { type: 'coupon'; code: string | null }
  | { type: 'filter'; filter: string };
type Reducer<S> = (state: S | undefined, action: Action) => S;
type Dispatch = (action: Action) => Action;
type Middleware<S> = (store: { getState: () => S; dispatch: Dispatch }) => (next: Dispatch) => Dispatch;

const cart: Reducer<Cart> = (state = { lines: {}, coupon: null }, action) => {
  switch (action.type) {
    case 'add': {
      const key = String(action.itemId);
      const quantity = (state.lines[key]?.quantity ?? 0) + (action.quantity ?? 1);
      return { ...state, lines: { ...state.lines, [key]: { itemId: action.itemId, quantity } } };
    }
    case 'remove': {
      const { [String(action.itemId)]: _, ...lines } = state.lines;
      return { ...state, lines };
    }
    case 'coupon':
      return { ...state, coupon: action.code };
    default:
      return state;
  }
};
const filter: Reducer<string> = (state = '', action) => (action.type === 'filter' ? action.filter : state);
const root: Reducer<State> = (state, action) => {
  const next = { cart: cart(state?.cart, action), filter: filter(state?.filter, action) };
  return state && next.cart === state.cart && next.filter === state.filter ? state : next;
};

function createStore<S>(reducer: Reducer<S>, middleware: Middleware<S>[]) {
  let state = reducer(undefined, { type: 'coupon', code: null });
  const listeners = new Set<() => void>();
  const base: Dispatch = (action) => {
    state = reducer(state, action);
    listeners.forEach((listener) => listener());
    return action;
  };
  const store = {
    getState: () => state,
    dispatch: base,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
  // Nothing calls the `dispatch` that these get.
  const chain = middleware.map((it) => it({ getState: store.getState, dispatch: (action) => store.dispatch(action) }));
  store.dispatch = chain.reduceRight((next, it) => it(next), base);
  return store;
}

function createSelector<S, A, B, R>(a: (state: S) => A, b: (state: S) => B, combine: (a: A, b: B) => R): (state: S) => R {
  let lastA: A;
  let lastB: B;
  let result: R;
  let has = false;
  return (state) => {
    const nextA = a(state);
    const nextB = b(state);
    if (!has || nextA !== lastA || nextB !== lastB) {
      result = combine(nextA, nextB);
      lastA = nextA;
      lastB = nextB;
      has = true;
    }
    return result;
  };
}

export function main(): string {
  const logged: string[] = [];
  let combined = 0;
  const selectLines = createSelector(
    (state: State) => state.cart.lines,
    (state: State) => state.filter,
    (lines, text) => {
      combined++;
      return Object.values(lines).filter((line) => String(line.itemId).includes(text));
    },
  );
  const logger: Middleware<State> = (store) => (next) => (action) => {
    const before = store.getState();
    const result = next(action);
    logged.push(`${action.type}${before === store.getState() ? ' same' : ''}`);
    return result;
  };
  const twice: Middleware<State> = () => (next) => (action) => {
    if (action.type === 'add' && action.itemId === 7) next(action);
    return next(action);
  };
  const store = createStore(root, [logger, twice]);
  let heard = 0;
  const stop = store.subscribe(() => {
    heard += selectLines(store.getState()).length;
  });
  for (let i = 0; i < 12; i++) store.dispatch({ type: 'add', itemId: i % 8, quantity: i % 3 });
  store.dispatch({ type: 'remove', itemId: 3 });
  store.dispatch({ type: 'remove', itemId: 99 });
  store.dispatch({ type: 'filter', filter: '7' });
  store.dispatch({ type: 'filter', filter: '7' });
  stop();
  store.dispatch({ type: 'coupon', code: 'TEN' });
  const { cart: held } = store.getState();
  const total = Object.entries(held.lines).map(([key, line]) => `${key}:${line.quantity}`);
  return [total.join(' '), held.coupon, heard, combined, logged.join(',')].join('\n');
}
