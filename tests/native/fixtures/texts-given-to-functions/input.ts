// Functions of objects and in variables that are only given texts of the program.
interface Row { index: number; cache: Record<string, string | number>; getValue(id: string): string | number }
interface Sort { id: string; descending: boolean }
const readers: Record<string, (index: number) => string | number> = { name: (index) => `row ${7 - index}`, size: (index) => (index * 5) % 7 };
function row(index: number): Row {
  const row: Row = {
    index, cache: {},
    getValue: (id) => {
      if (row.cache.hasOwnProperty(id)) return row.cache[id];
      row.cache[id] = readers[id](index);
      return row.cache[id];
    },
  };
  return row;
}
function sorted(rows: Row[], sorts: Sort[]): Row[] {
  return [...rows].sort((a, b) => {
    for (const { id, descending } of sorts) {
      const left = a.getValue(id), right = b.getValue(id);
      if (left !== right) return (left < right ? -1 : 1) * (descending ? -1 : 1);
    }
    return a.index - b.index;
  });
}
// Several functions of one kind, some of which look at the text itself.
type Format = (unit: 'px' | 'em' | 'percent', value: number, side?: 'left' | 'right') => string;
const formats: Format[] = [
  (unit, value) => value + (unit === 'percent' ? '%' : unit),
  (unit, value, side) => [unit.toUpperCase(), unit.length, value, side, side?.length].join('/'),
  (unit, _value, side = 'left') => `${side}-${unit}`,
  () => 'nothing',
];
// A parameter that changes, one that a function keeps, and one for a list's method.
interface Log { names: string[]; add(name: string): () => string; is(name: string): boolean }
function log(): Log {
  const names: string[] = [];
  return {
    names,
    add(name) { if (name === 'b') name = 'c'; names.push(name); return () => `${name}!`; },
    is: (name) => names.includes(name),
  };
}
// Other texts reach this one.
interface Shout { say(text: string): string }
const shout: Shout = { say: (text) => (text === 'hello' ? 'known' : text.toUpperCase()) };
async function later(run: (state: 'on' | 'off') => Promise<string>): Promise<string> { return (await run('on')) + (await run('off')); }
export async function main() {
  const rows = [0, 1, 2, 3, 4, 5, 6, 7].map(row);
  console.log(sorted(rows, [{ id: 'size', descending: true }, { id: 'name', descending: false }]).map((it) => it.index).join());
  console.log(rows[1].cache, rows[1].getValue('name'));
  for (const format of formats) console.log(format('px', 1), format('em', 2, 'right'), format('percent', 3, undefined));
  const it = log(), added = ['a', 'b'].map(it.add).map((text) => text());
  console.log(added, it.names, it.is('c'), ['a', 'b'].filter(it.is));
  console.log(shout.say('hello'), shout.say(['a', 'b'].join('-')));
  console.log(await later(async (state) => { await null; return state === 'on' ? state : `${state}.`; }));
}
