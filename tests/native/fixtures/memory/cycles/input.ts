// Objects that refer to each other are freed once nothing else refers to them. Node collects
// whenever it likes, so what this prints is in expected.txt.

class Tree {
  children: Tree[] = [];
  constructor(readonly parent?: Tree) {
    parent?.children.push(this);
  }
}

const cycles: Record<string, () => object> = {
  objects() {
    const first: { next?: object } = {};
    first.next = { next: first };
    return first;
  },
  tree() {
    const root = new Tree();
    new Tree(new Tree(root));
    return root;
  },
  closure() {
    const self = { me: () => self };
    return self;
  },
  recursion() {
    const countdown = (n: number): number => (n > 0 ? countdown(n - 1) : n);
    countdown(3);
    return countdown;
  },
  map() {
    const map = new Map<string, object>();
    map.set('self', map);
    return map;
  },
  class() {
    return class {
      static create() {
        return new this();
      }
    };
  },
  promise() {
    const holder: { promise?: Promise<object> } = {};
    holder.promise = Promise.resolve(holder);
    return holder;
  },
  'weak map'() {
    const key = {};
    weak.set(key, { key });
    return key;
  },
  listener() {
    const target = new EventTarget();
    target.addEventListener('change', () => target);
    return target;
  },
  'followed signal'() {
    const { signal } = new AbortController();
    const any = AbortSignal.any([signal]);
    any.addEventListener('abort', () => signal);
    return signal;
  },
  'abort reason'() {
    const controller = new AbortController();
    controller.abort({ signal: controller.signal });
    return controller.signal;
  },
  'event target'() {
    const target = new EventTarget() as EventTarget & { last?: Event };
    const event = new Event('change');
    target.last = event;
    target.dispatchEvent(event);
    return target;
  },
  request() {
    const controller = new AbortController();
    return new Request('http://localhost/', { signal: controller.signal });
  },
  'request that is listened to'() {
    const controller = new AbortController();
    const request = new Request('http://localhost/', { signal: controller.signal });
    request.signal.addEventListener('abort', () => request);
    return request;
  },
};

const weak = new WeakMap<object, object>();

export async function main() {
  const kept = cycles.tree() as Tree;
  for (const [name, create] of Object.entries(cycles)) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) refs.push(new WeakRef(create()));
    await null;
    // Enough new cycles for a collection of everything.
    for (let i = 0; i < 30_000; i++) cycles.objects();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
  // Only the controller is left to refer to the request's signal, which is listened to.
  const controller = new AbortController();
  new Request('http://localhost/', { signal: controller.signal }).signal
    .addEventListener('abort', () => console.log('aborted'));
  await null;
  for (let i = 0; i < 30_000; i++) cycles.objects();
  controller.abort();
  console.log(kept.children[0].children[0].parent?.parent === kept);
}
