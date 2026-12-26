import { bounds, deepest, find, Named, Point, scale, Tree, twice } from './barrel.js';
import { Late, seen } from './cyclic.js';
import { distinct, distinctTwice } from './omitted.js';
import { Unused, Vector } from './vector.js';

class Shape {
  corners: Vector[] = [new Vector(0, 0)];
  tree: Tree | undefined;

  grow(by: Vector) {
    this.corners.push(this.corners[this.corners.length - 1]!.add(by));
    return this;
  }

  total() {
    let total = 0;
    for (const corner of this.corners) total += corner.length();
    return total;
  }
}

export function unused() {
  return new Unused().value;
}

export function main() {
  const shape = new Shape().grow(new Point(3, 4)).grow(new Vector(3, 4));
  console.log(shape.corners.length, shape.total(), shape.corners[1]!.reads());

  const root = new Tree('root', new Vector(1, 2));
  root.append(new Tree('a', new Vector(3, 4))).append(new Tree('b', new Vector(5, 6)));
  root.append(new Tree('c', shape.corners[2]!));
  shape.tree = root;
  console.log(deepest(root).label, find(root, 'c')?.position.x, find(root, 'd') === undefined);
  console.log(find(root, 'b')!.parent!.parent === shape.tree);

  const box = bounds(root);
  box.depth += 1;
  console.log(box.x, box.y, box.depth, scale(box.y, 21), twice('ab'), twice(2));

  const later = () => root.children[1]!.label;
  console.log(later());

  const classes: Record<string, new () => { value: number }> = { Named };
  console.log(new classes['Named']!().value, new Named() instanceof Named);
  console.log(seen, new Late().value);

  try {
    const missing = find(root, 'nothing') as Tree;
    console.log(missing.position.x);
  } catch (error) {
    console.log((error as Error).message);
  }

  console.log(distinct([1, 2, 2]), distinctTwice([1, 2, 2]));

  // Trees that lead to each other are collected.
  let count = 0;
  for (let index = 0; index < 2000; index++) {
    const tree = new Tree('t', new Vector(index, index));
    tree.append(new Tree('u', new Vector(index, 1)));
    count += deepest(tree).position.y;
  }
  console.log(count);
}
