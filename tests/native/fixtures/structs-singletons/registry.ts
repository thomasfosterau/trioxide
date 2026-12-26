class Registry {
  static made = 0;
  private names: string[] = [];
  constructor(readonly capacity: number) {
    Registry.made++;
  }
  add(name: string): this {
    if (this.names.length < this.capacity) this.names.push(name);
    return this;
  }
  get size(): number {
    return this.names.length;
  }
}

export function sizeOf(registry: Registry): number {
  return registry.size;
}

export default Registry;
