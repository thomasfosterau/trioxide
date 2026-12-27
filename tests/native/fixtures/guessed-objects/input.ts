// Callbacks that a library calls with any value, though in fact they get objects of a few literals.

interface Item {
  id: number;
  price: number;
  quantity: number;
}

interface Cart {
  items: Item[];
  coupon: string;
}

/** Knows nothing of what it holds, as a library does. */
function createStore(initial: any): any {
  let state = initial;
  const listeners = new Set<(state: any) => void>();
  return {
    get: () => state,
    set(update: any) {
      state = typeof update === 'function' ? update(state) : update;
      for (const listener of listeners) listener(state);
    },
    subscribe(listener: (state: any) => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

const add = (id: number, price: number) => (old: Cart) => ({
  ...old,
  items: [...old.items, { id, price, quantity: 1 }],
});

const more = (id: number) => (old: Cart) => ({
  ...old,
  items: old.items.map((item) => (item.id === id ? { ...item, quantity: item.quantity + 1 } : item)),
});

function total(cart: Cart): number {
  return cart.items.reduce((sum, item) => sum + item.price * item.quantity, 0);
}

function describe(cart: Cart): string {
  const parts = cart.items.map((item) => `${item.quantity} of ${item.id}`);
  return `${parts.join(', ')} (${cart.coupon || 'no coupon'}): ${total(cart)}`;
}

function show(value: unknown): string {
  return `${JSON.stringify(value)} ${Object.keys(value as object).join()}`;
}

/** Reads a name that objects of one literal have, but gets others too. */
function price(item: { price: number }): string {
  return String(item.price);
}

function reprice(item: { price: number; quantity: number }, by: number): void {
  item.price *= by;
}

export function main(): void {
  const store = createStore({ items: [], coupon: '' });
  const lines: string[] = [];
  const stop = store.subscribe((cart: Cart) => lines.push(describe(cart)));
  store.set(add(1, 5));
  store.set(add(2, 7.5));
  store.set(more(2));
  store.set((old: Cart) => ({ ...old, coupon: 'TEN' }));
  store.set((old: Cart) => ({ ...old, items: old.items.filter((item) => item.id !== 1) }));
  stop();
  for (const line of lines) console.log(line);
  console.log(show(store.get()));
  console.log(show(store.get().items[0]));

  // What isn't of those literals takes the other copy, with the same results.
  const others: any[] = [
    { price: 1 },
    JSON.parse('{"id":3,"price":4,"quantity":2,"note":"x"}'),
    Object.create({ price: 9, quantity: 3 }),
    new (class {
      get price() {
        return 12;
      }
      quantity = 1;
    })(),
    store.get().items[0],
  ];
  console.log(others.map(price).join());
  store.set({ items: others, coupon: undefined });
  console.log(total(store.get()), describe(store.get()));
  store.set((old: Cart) => ({ ...old, coupon: 'x' }));
  console.log(Object.keys(store.get()).join());

  // Changes are those of one object, whichever code makes them.
  const item: any = store.get().items[4];
  reprice(item, 2);
  item.quantity = 5;
  console.log(price(item), total({ items: [item], coupon: '' }), item === store.get().items[4]);
  const copy: any = { ...item };
  copy.price = 1;
  copy.extra = true;
  console.log(show(copy), price(item));

  // Properties that such code adds are copied too, in their order.
  const other = createStore({ items: [], coupon: 'a' });
  const state: any = other.get();
  state.note = 'n';
  state[Symbol.for('mark')] = 1;
  Object.defineProperty(state, 'count', { enumerable: true, get: () => state.items.length });
  Object.defineProperty(state, 'hidden', { value: 1 });
  other.set(add(3, 2));
  other.set((old: Cart) => ({ ...old, coupon: 'b' }));
  console.log(show(other.get()), other.get()[Symbol.for('mark')], 'hidden' in other.get());

  // One that isn't there throws as before.
  for (const wrong of [undefined, null]) {
    try {
      store.set(wrong);
      store.set(add(1, 1));
    } catch (error) {
      console.log((error as Error).constructor.name);
    }
  }
  try {
    console.log(price(5 as any), price('text' as any));
    price(null as any);
  } catch (error) {
    console.log((error as Error).constructor.name);
  }
  // What it says names the variables as the program does.
  for (const change of [
    (old: any) => ({ ...old, items: old.items.nothing(old.coupon) }),
    (old: any) => ({ ...old, items: old.items.map((item: any) => item.id.x.y + item.price * item.quantity) }),
  ]) {
    try {
      other.set(change);
    } catch (error) {
      console.log((error as Error).message);
    }
  }
}
