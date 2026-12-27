// Functions and classes of JavaScript modules are copied for each type they are used with, like
// generic ones.

// @ts-ignore
import { Stack, chunk, last, lasts, twice, unique } from './helpers.js';

export function main(): string {
  const lines: string[] = [];
  const points = [0, 1, 2, 3, 4, 5, 6].map((it) => ({ x: it % 3, y: it }));
  const numbers = points.map((it) => it.y);
  const texts = points.map((it) => `t${it.x}`);

  lines.push(`${last(points).y} ${last(numbers)} ${last(texts)} ${last([])}`);
  lines.push(chunk(points, 3).map((it: any) => last(it).y).join());
  lines.push(chunk(numbers, 2).map((it: any) => it.length).join());
  lines.push(`${lasts(texts, 3).join()} ${lasts(points, 3).map((it: any) => it.x).join()}`);
  lines.push(`${unique(points).length} ${unique(numbers).join()} ${unique(texts).join()}`);

  const jobs = new Stack();
  const names = new Stack();
  for (const it of points) jobs.push(it);
  for (const it of texts) names.push(it).push('-');
  let sum = 0;
  while (jobs.size) sum += jobs.pop().y;
  lines.push(`${sum} ${jobs.pop()} ${names.size} ${names.pop()}${names.pop()}`);
  lines.push(`${jobs instanceof Stack} ${names instanceof Stack} ${jobs.constructor === names.constructor}`);

  lines.push(twice(1).join(), twice('a').join(), [1, 2].map(twice).join());
  return lines.join('\n');
}
