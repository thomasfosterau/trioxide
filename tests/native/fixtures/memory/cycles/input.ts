// Objects that refer to each other are freed once nothing else refers to them. Node collects
// whenever it likes, so what this prints is in expected.txt.

class Tree {
  children: Tree[] = [];
  constructor(readonly parent?: Tree) {
    parent?.children.push(this);
  }
}

class Group {
  members: Member[] = [];
  first?: Member;
}

/** Its constructor gives it new instances before and after others refer to it. */
class Member {
  notes: Note[] = [];
  own: Note;
  last?: Note;
  constructor(readonly group: Group, isKnown: boolean) {
    const own = new Note();
    // It refers to an older instance, which then gets it.
    if (isKnown) own.about = this;
    this.own = own;
    if (isKnown) group.members.push(this);
    this.last = new Note();
    this.notes = [this.last];
  }
}

class Note {
  about?: Member;
}

class Link {
  next: Link | null = null;
}

/** Links added at the end, from the first to the last. */
function chain(): [Link, Link] {
  const first = new Link();
  let last = first;
  for (let i = 0; i < 5; i++) {
    last.next = new Link();
    last = last.next;
  }
  return [first, last];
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
  member() {
    const member = new Member(new Group(), true);
    return member.group;
  },
  'member of its own note'() {
    const member = new Member(new Group(), false);
    member.own.about = member;
    return member;
  },
  'member of its last note'() {
    const member = new Member(new Group(), true);
    member.group.members.length = 0;
    member.notes[0].about = member;
    return member;
  },
  'member that its note knew first'() {
    const member = new Member(new Group(), true);
    member.group.members = [];
    return member;
  },
  'first of a group'() {
    const group = new Group();
    group.first = new Member(group, false);
    return group;
  },
  ring() {
    const [first, last] = chain();
    last.next = first;
    return first;
  },
  'ring from the middle'() {
    const [first, last] = chain();
    last.next = first.next;
    return last;
  },
  'ring closed by a new link'() {
    const [first, last] = chain();
    const link = new Link();
    link.next = first;
    last.next = link;
    return first;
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
  'function given to others'() {
    const listeners: unknown[] = [];
    const cancel: any = () => listeners.splice(listeners.indexOf(cancel), 1);
    listeners.push(cancel);
    cancel();
    return cancel;
  },
  'function that waits for itself'() {
    const next: any = async () => {
      await new Promise(() => {});
      return next;
    };
    next();
    return next;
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
