// Changes `Object.prototype` and `Array.prototype` through constants that were only compared
// before.

import { shared } from './shared.js';

const proto = Object.getPrototypeOf({});

function add(target: any, name: string, value: unknown): void {
  target[name] = value;
}

export function main(): void {
  const points: { x: number; y?: number }[] = [{ x: 1 }, { x: 2, y: 3 }];
  const sum = () => points.reduce((all, { x, y }) => all + x + (y ?? 0), 0);
  console.log(proto === Object.prototype, sum(), points[5]);
  add(proto, 'y', 10);
  console.log(sum());
  delete proto.y;
  shared[5] = { x: 50 };
  console.log(points[5].x, sum());
  delete shared[5];
}
