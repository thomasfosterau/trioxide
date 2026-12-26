import { patch, Patched } from "./patched.js";

// Methods that are replaced after they were bound.

class Mixed {
  constructor() {
    this.early = this.speak.bind(this);
    Object.assign(this, { speak: () => "assigned" });
  }
  early: () => string;
  speak(): string {
    return "method";
  }
}

export function main(): void {
  const mixed = new Mixed();
  console.log(mixed.early(), mixed.speak());

  const patched = new Patched(3);
  const early = patched.reader();
  patch();
  console.log(early(), patched.reader()(), patched.read());
}
