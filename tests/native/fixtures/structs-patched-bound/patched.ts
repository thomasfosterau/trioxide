import { replace } from "./replace.js";

export class Patched {
  constructor(private value: number) {}
  read(): number {
    return this.value;
  }
  reader(): () => number {
    return this.read.bind(this);
  }
}

export function patch(): void {
  replace(Patched.prototype);
}
