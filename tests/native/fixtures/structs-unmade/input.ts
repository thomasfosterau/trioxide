// Classes of a library that the program makes no instances of, next to related ones that it does.
class Subscribable {
  protected listeners = new Set<() => void>();
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }
}
class FocusManager extends Subscribable {
  #focused = false;
  setFocused(focused: boolean): void {
    this.#focused = focused;
    for (const listener of this.listeners) listener();
  }
  get focused(): boolean {
    return this.#focused;
  }
}
class QueryObserver extends Subscribable {
  #count = 0;
  constructor(readonly query: Query) {
    super();
  }
  refetch(options: { force: boolean }): number {
    return options.force ? ++this.#count : this.#count;
  }
  get count(): number {
    return this.#count;
  }
}
class Query {
  observers: QueryObserver[] = [];
  find(): QueryObserver | undefined {
    return this.observers.find((it) => it.count > 0);
  }
  onFocus(): string {
    const observer = this.find();
    const count = observer?.refetch({ force: true });
    this.observers.forEach((it) => {
      it.refetch({ force: false });
    });
    const total = this.observers.reduce((sum, it) => sum + it.count, 0);
    return `${count} ${total} ${this.observers.length}`;
  }
}

export function main(): void {
  const manager = new FocusManager();
  const query = new Query();
  const results: string[] = [];
  const stop = manager.subscribe(() => results.push(`${manager.focused} ${query.onFocus()}`));
  manager.setFocused(true);
  manager.setFocused(false);
  stop();
  manager.setFocused(true);
  console.log(results.join(', '), manager.focused);
}
