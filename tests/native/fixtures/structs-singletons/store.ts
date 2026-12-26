export interface Listener {
  readonly name: string;
  notify(value: number): void;
}

class Clock {
  now = 0;
  advance(by: number): void {
    this.now += by;
  }
  isLate(limit: number): boolean {
    return this.now > limit;
  }
}

class Setting {
  constructor(public label: string) {}
}

export const clock = new Clock();
export const listeners: Listener[] = [];
export let primary = new Setting("first");
export let fallback: Setting | null = null;

export function register(listener: Listener): void {
  listeners.push(listener);
}

export function renew(label: string): void {
  fallback = primary;
  primary = new Setting(label);
}
