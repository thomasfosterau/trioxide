interface Row { id: string; text: string; done: boolean; priority: number; note?: string }
type Column = keyof Row;
interface Sort { by: Column; descending: boolean }
function rows(): Row[] {
  return Array.from({ length: 6 }, (_, i) => ({ id: `r${i}`, text: `row ${(i * 5) % 7}`, done: i % 2 === 0, priority: (i * 37) % 11, note: i % 3 ? undefined : `n${i}` }));
}
function sorted(all: Row[], { by, descending }: Sort): Row[] {
  const sign = descending ? -1 : 1;
  return [...all].sort((a, b) => (a[by]! < b[by]! ? -sign : a[by]! > b[by]! ? sign : 0));
}
const columns: { key: Column; title: string }[] = [{ key: 'id', title: 'Id' }, { key: 'done', title: 'Done' }, { key: 'priority', title: 'Priority' }, { key: 'note', title: 'Note' }];
// Rows that JSON has.
function parsed(): string {
  const text = JSON.stringify(rows().map(({ id, done, priority }) => ({ id, done, priority })));
  const all: Pick<Row, 'id' | 'done' | 'priority'>[] = JSON.parse(text);
  const by: ('id' | 'done' | 'priority')[] = ['priority', 'done', 'id'];
  return by.map((name) => [...all].sort((a, b) => (a[name] > b[name] ? -1 : a[name] < b[name] ? 1 : 0)).map((row) => row.id).join()).join(' ');
}
// Objects of which something else assigns properties by name, or goes through them, stay dictionaries.
interface Settings { theme: string; size: number; wide: boolean }
function change(changes: [keyof Settings, string | number | boolean][]): Settings {
  const settings: Settings = { theme: 'light', size: 12, wide: false };
  for (const [name, value] of changes) (settings as Record<keyof Settings, unknown>)[name] = value;
  return settings;
}
interface Limits { most: number; label: string; least?: number }
function described(limits: Limits): string {
  const parts: string[] = [];
  for (const name in limits) parts.push(`${name}:${limits[name as keyof Limits]}`);
  return parts.join();
}
// An object, a list and a function among the properties.
interface Field { name: string; tags: string[]; at: { line: number }; show(): string }
function parts(field: Field, names: (keyof Field)[]): string {
  return names.map((name) => { const it = field[name]; return typeof it === 'function' ? it() : JSON.stringify(it); }).join(' ');
}
// Two objects compared by a property.
interface Size { width: number; label?: string; wide: boolean }
function compared(a: Size, b: Size, by: keyof Size): string {
  const isLess = a[by]! < b[by]!, isMore = a[by]! >= b[by]!;
  return [isLess, isMore, a[by] === b[by], a[by] !== b[by]].map(Number).join('');
}
interface Span { start: number; name: string; tags: string[]; at: { line: number } }
function spans(a: Span, b: Span, by: keyof Span): string {
  return [a[by] < b[by], a[by] > b[by], a[by] === b[by]].map(Number).join('');
}
// Sets of which some are missing.
class Index {
  private readonly keys = new Map<string, Set<string>>();
  private readonly counts = new Map<string, Map<string, number>>();
  add(name: string, key: string): void {
    let keys = this.keys.get(name);
    if (!keys) this.keys.set(name, (keys = new Set()));
    keys.add(key);
    const counts = this.counts.get(name) ?? new Map<string, number>();
    this.counts.set(name, counts.set(key, (counts.get(key) ?? 0) + 1));
  }
  of(name: string): string[] { return [...(this.keys.get(name) ?? [])].map((key) => key.toUpperCase()); }
  counted(name: string): string { return [...(this.counts.get(name) || [])].map(([key, count]) => `${key}${count}`).join(); }
}
export function main() {
  const all = rows();
  const sorts: Sort[] = [{ by: 'priority', descending: false }, { by: 'text', descending: true }, { by: 'done', descending: false }];
  for (const sort of sorts) console.log(sort.by, sorted(all, sort).map((row) => row.id).join());
  for (const row of all.slice(0, 2)) console.log(columns.map(({ key, title }) => `${title}=${row[key]}`).join(' '));
  const missing: string = ['x', 'Priority'.toLowerCase()][all.length % 2];
  console.log((all[0] as unknown as Record<string, unknown>)[missing]);
  const found = all.find((row) => row.priority > 100);
  try { console.log(found![columns[0].key]); } catch (error) { console.log((error as Error).message); }
  console.log(found?.[columns[0].key]);
  console.log(parsed());
  console.log(change([['size', 14], ['wide', true]]), change([]).theme);
  console.log(described({ most: 3, label: 'few' }), described({ least: 1, most: 2, label: 'some' }));
  const field: Field = { name: 'f', tags: ['a'], at: { line: 3 }, show: () => 'shown' };
  console.log(parts(field, ['name', 'tags', 'at', 'show']));
  const index = new Index();
  for (const key of ['a', 'b', 'a']) index.add('x', key);
  console.log(index.of('x'), index.of('y'), index.counted('x'), index.counted('y'));
  const sizes: Size[] = [{ width: 2, wide: false }, { width: 10, label: 'b', wide: true }, { width: 10, label: 'a', wide: true }, { width: NaN, wide: false }];
  const names: (keyof Size)[] = ['width', 'label', 'wide', missing as keyof Size];
  for (const a of sizes) console.log(sizes.map((b) => names.map((name) => compared(a, b, name)).join(' ')).join(' | '));
  const tags = ['b'], first: Span = { start: 1, name: 'x', tags, at: { line: 1 } };
  const second: Span = { start: 1, name: 'y', tags: ['c'], at: first.at }, third: Span = { ...first, tags: ['b'] };
  for (const by of ['start', 'name', 'tags', 'at'] as (keyof Span)[]) console.log(spans(first, second, by), spans(first, third, by), spans(first, first, by), by);
}
