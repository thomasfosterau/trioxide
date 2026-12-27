export interface Row {
  id: number;
  name: string;
}
export async function slowRow(id: number, jobs: number): Promise<Row> {
  for (let i = 0; i < jobs; i++) await null;
  if (id < 0) throw new RangeError(`no row ${id}`);
  return { id, name: `row ${id}` };
}
export async function size(it: number): Promise<number> {
  return it * 2;
}
export function load(ids: number[], jobs: number) {
  return Promise.all(ids.map((id) => slowRow(id, jobs)));
}
export function pair(id: number, jobs: number) {
  if (id === 99) throw new TypeError("thrown at once");
  const first = slowRow(id, jobs);
  return Promise.all([first, size(id), slowRow(id + 1, jobs), "plain", 7]);
}
export const find = (id: number, jobs: number) => slowRow(id, jobs);
