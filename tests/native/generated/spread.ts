export function spread(count: number) {
  const numbers = [1, 2, 3];
  const copy = [0, ...numbers, +count];
  copy.push(...numbers, 4);
  copy.unshift(-1);
  const removed = copy.splice(1, 2, 7, ...numbers);
  const rows = [numbers, removed];
  return copy.concat(rows[1], 5).length + Math.max(...copy) + Math.min(...rows[0]);
}
