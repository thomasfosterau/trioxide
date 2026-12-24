import { Vector } from './vector.js';

export class Tree {
  parent: Tree | null = null;
  children: Tree[] = [];
  position: Vector;
  label;

  constructor(label: string, position: Vector) {
    this.label = label;
    this.position = position;
  }

  append(child: Tree): Tree {
    child.parent = this;
    this.children.push(child);
    return child;
  }
}

/** Its parameters and result are instances in other modules too. */
export function deepest(tree: Tree): Tree {
  let result = tree;
  while (result.children.length > 0) result = result.children[0]!;
  return result;
}

export function find(tree: Tree, label: string): Tree | undefined {
  if (tree.label === label) return tree;
  for (const child of tree.children) {
    const found = find(child, label);
    if (found) return found;
  }
  return undefined;
}

/** Only numbers get here, from other modules. */
export function scale(value: number, by: number) {
  return value * by;
}

/** Numbers here, but a string elsewhere. */
export function twice(value: any) {
  return value + value;
}
twice(1);

export function bounds(tree: Tree) {
  const { x, y } = tree.position;
  return { x, y, depth: 0 };
}
