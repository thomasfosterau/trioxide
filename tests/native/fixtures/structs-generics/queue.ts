class Node<T> {
  next: Node<T> | null = null;
  constructor(readonly value: T) {}
}

/** Used with several types by `input.ts`, also through `index.ts`. */
export class Queue<T> {
  static made = 0;
  static of<T>(...items: T[]): Queue<T> {
    const queue = new Queue<T>();
    for (const item of items) queue.push(item);
    return queue;
  }

  private head: Node<T> | null = null;
  private tail: Node<T> | null = null;
  size = 0;

  constructor() {
    Queue.made++;
  }

  push(value: T): this {
    const node = new Node(value);
    if (this.tail) this.tail.next = node;
    else this.head = node;
    this.tail = node;
    this.size++;
    return this;
  }

  shift(): T | undefined {
    const node = this.head;
    if (!node) return undefined;
    this.head = node.next;
    if (!this.head) this.tail = null;
    this.size--;
    return node.value;
  }

  where(test: (value: T) => boolean): Queue<T> {
    const found = new Queue<T>();
    for (const value of this) if (test(value)) found.push(value);
    return found;
  }

  *[Symbol.iterator](): Generator<T> {
    for (let node = this.head; node; node = node.next) yield node.value;
  }
}

export default class Pair<A, B> {
  constructor(
    readonly first: A,
    readonly second: B,
  ) {}
  swap(): Pair<B, A> {
    return new Pair(this.second, this.first);
  }
}
