import { clock, fallback, listeners, primary as main_, register, renew, type Listener } from "./store.js";
import Registry, { sizeOf } from "./registry.js";
import kind from "./kind.js";

// Modules that export the instances they work with, and default exports of variables.

class Counter implements Listener {
  seen = 0;
  constructor(readonly name: string) {}
  notify(value: number): void {
    this.seen += value;
  }
}

function nameOf(value: unknown): string {
  return (value as object).constructor.name;
}

export function main(): void {
  clock.advance(2);
  clock.advance(3);
  console.log(clock.now, clock.isLate(4), clock.isLate(9));

  const counter = new Counter("a");
  register(counter);
  register(new Counter("b"));
  for (const listener of listeners) listener.notify(clock.now);
  console.log(counter.seen, listeners.length, listeners[1].name);

  console.log(main_.label, fallback === null ? "none" : fallback.label);
  renew("second");
  console.log(main_.label, fallback === null ? "none" : fallback.label);

  const registry = new Registry(3);
  registry.add("x").add("y");
  console.log(sizeOf(registry), registry.capacity, Registry.made, kind);

  // Only the name of these is used.
  const made = [new Map(), [], /x/, {}].map(nameOf);
  console.log(made.join(), made[0].constructor === String);
}
