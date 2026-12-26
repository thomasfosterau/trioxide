// Instances of classes that code which doesn't know them also has are freed, with the objects
// that stand for them, once nothing else refers to them. Node collects whenever it likes, so what
// this prints is in expected.txt.

class Branch {
  parent: Branch | undefined;
  data: unknown;
  constructor(parent?: Branch) {
    this.parent = parent;
  }
  grow(): Branch {
    return new Branch(this);
  }
}

const attached = new WeakMap<object, unknown>();

function same(value: any): any {
  return value;
}

const shapes: [string, () => Branch][] = [
  ['alone', () => new Branch()],
  ['parents', () => new Branch().grow().grow()],
  ['itself', () => {
    const branch = new Branch();
    branch.parent = branch;
    return branch;
  }],
  ['its own object', () => {
    const branch = new Branch();
    branch.data = [branch];
    return branch;
  }],
  ['a closure', () => {
    const branch = new Branch();
    branch.data = () => branch;
    return branch;
  }],
  ['an added property', () => {
    const branch = new Branch();
    same(branch).extra = { branch };
    return branch;
  }],
  ['a weak map', () => {
    const branch = new Branch();
    attached.set(branch, { branch });
    return branch;
  }],
];

export async function main(): Promise<void> {
  const kept = new Branch();
  same(kept).extra = 'kept';
  attached.set(kept, 'attached');
  for (const [name, create] of shapes) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 20; i++) {
      refs.push(new WeakRef(same(create())));
    }
    // What a WeakRef was made with lives until the job ends.
    await null;
    const garbage: unknown[] = [];
    for (let i = 0; i < 40000; i++) {
      const it: { self?: unknown } = {};
      it.self = it;
      garbage[i % 10] = it;
    }
    console.log(name, refs.filter((it) => it.deref() !== undefined).length);
  }
  console.log(same(kept).extra, attached.get(kept));
}
