export default class Registry {
  private static readonly names: string[] = [];
  static size = 0;
  static add(name: string): void {
    this.names.push(name);
    this.size = this.names.length;
  }
  readonly #entries: string[] = [];
  static of(names: string[]): Registry {
    const registry = new Registry();
    for (const name of names) registry.#entries.push(name);
    return registry;
  }
  has(name: string): boolean {
    return this.#entries.includes(name);
  }
  static list(): string {
    return Registry.names.join('/');
  }
}
