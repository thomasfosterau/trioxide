// Lists that hold lists like themselves.
type Nested = (number | Nested)[];

function count(list: Nested): number {
  return list.reduce((sum: number, it) => sum + (typeof it === "number" ? it : count(it)), 0);
}

export function main(): void {
  const list: Nested = [1];
  list.push([2, [3]]);
  console.log(list, { list }, count(list));
  console.log(JSON.stringify(list), JSON.stringify({ list, plain: [[1], [2]] }));
  console.log(structuredClone({ list }));
}
