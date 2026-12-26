import { Branch, Tree, treeOf } from "./tree.js";
import { visits, Visitor } from "./visitor.js";
import { log } from "./log.js";

// Modules that import each other in a cycle, with classes that use and extend each other.

class Depth extends Visitor {
  deepest = 0;
  override enter(branch: Branch, depth: number): void {
    super.enter(branch, depth);
    if (depth > this.deepest) this.deepest = depth;
  }
}

export function main(): void {
  const tree: Tree = treeOf(3);
  const visitor = new Depth();
  tree.accept(visitor);
  console.log(tree.size(), visitor.deepest, visitor.count, visits());
  const branch = tree.root;
  console.log(branch.describe(), branch instanceof Branch, branch.left?.describe());
  console.log(log.join(", "));
}
