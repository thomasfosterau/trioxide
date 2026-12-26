import { log } from "./log.js";
import { type Branch, half, nameNow, Tree } from "./tree.js";

export const early = half(9);
log.push(`visitor, ${nameNow()}`);
let all = 0;

export function visits(): number {
  return all;
}

export class Visitor {
  count = 0;
  enter(_branch: Branch, _depth: number): void {
    this.count++;
    all++;
  }
  visit(tree: Tree): this {
    tree.accept(this);
    return this;
  }
}
