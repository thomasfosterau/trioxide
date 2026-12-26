// TypeScript leaves out declarations without a value for older targets, as `declare` does.
export class Removable {
  declare gcTime: number;
  declare tag: string | undefined;
  declare other: Removable;
  #timer = 0;
  setTime(time: number): void {
    this.gcTime = Math.max(this.gcTime || 0, time);
  }
  setTag(tag?: string): void {
    this.tag = tag;
  }
  link(it: Removable): void {
    this.other = it;
  }
  grow(): number {
    this.gcTime++;
    this.gcTime += 2;
    return this.gcTime + this.#timer;
  }
}
class Query extends Removable {
  declare options: Record<string, unknown>;
  declare observers: string[];
  declare state: string;
  declare hash: string;
  constructor(hash: string, options: Record<string, unknown>) {
    super();
    this.setOptions(options);
    this.observers = [];
    this.hash = hash;
    this.state = 'idle';
  }
  setOptions(options: Record<string, unknown>): void {
    this.options = { ...options };
    if ('time' in options) this.setTime(options['time'] as number);
  }
  run(): string {
    this.state = 'busy';
    return this.state;
  }
}
