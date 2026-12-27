// Numbers that become texts only to name properties.
interface Item { id: number; name: string; price: number }
interface State { byId: Record<string, Item>; ids: number[] }
function load(items: Item[]): State {
  return { byId: Object.fromEntries(items.map((item) => [String(item.id), item])), ids: items.map((item) => item.id) };
}
function price(state: State, id: number, value: number): State {
  const key = String(id), old = state.byId[key];
  return { ...state, byId: { ...state.byId, [key]: { ...old, price: value } } };
}
function remove(state: State, id: number): State {
  const { [`${id}`]: _, ...byId } = state.byId;
  return { byId, ids: state.ids.filter((it) => it !== id) };
}
// Entries whose first element can be missing.
function maybe(ids: (number | undefined)[]): string {
  const found: Record<string, number> = Object.fromEntries(ids.map((id, index) => [String(id), index]));
  return JSON.stringify(found) + found[String(ids[0])] + found['undefined'];
}
// Names that no array index has.
function odd(numbers: number[]): string {
  const counts: Record<string, number> = {};
  for (const it of numbers) counts[String(it)] = (counts[`${it}`] ?? 0) + 1;
  return Object.entries(counts).map(([name, count]) => `${name}:${count}`).join(' ');
}
// The text is needed for more than the name.
function labels(ids: number[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const id of ids) { const key = String(id); out[key] = key + key.length; }
  return out;
}
// Another `String`.
function shadowed(record: Record<string, number>, id: number): number | undefined {
  const String = (it: number) => `n${it}`;
  return record[String(id)];
}
class Id { constructor(readonly value: number) {} toString(): string { return `id-${this.value}`; } }
function objects(ids: Id[]): string {
  const seen: Record<string, number> = {};
  for (const id of ids) seen[String(id)] = id.value;
  return Object.keys(seen).join();
}
function elements(list: string[], index: number): string { return list[String(index) as unknown as number] ?? 'none'; }
export function main() {
  let state = load([{ id: 10, name: 'ten', price: 1 }, { id: 2, name: 'two', price: 2 }, { id: 30, name: 'thirty', price: 3 }]);
  console.log(Object.keys(state.byId));
  state = price(price(state, 2, 20), 4, 40);
  console.log(Object.keys(state.byId), state.byId[String(4)].name);
  console.log(Object.keys(remove(state, 10).byId), remove(state, 11).ids);
  console.log(maybe([undefined, 3, 1]), maybe([5]));
  console.log(odd([1, 0, -0, -1, 1.5, NaN, 1e21, 1e-7, 4294967295, 4294967294, Infinity, 1.5, -0]));
  console.log(labels([3, 1, 22]));
  console.log(shadowed({ '1': 1, n1: 2 }, 1), shadowed({ '1': 1 }, 1));
  console.log(objects([new Id(1), new Id(2)]));
  console.log(elements(['a', 'b'], 1), elements(['a'], 1), elements(['a'], -0));
}
