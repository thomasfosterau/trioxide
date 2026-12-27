// Values from code that the compiler knows nothing of, whose types only declarations say. They go
// to fields, elements and results, and are computed with.
import { Store, later, read, rows, settings } from './library.js';

interface Item {
  id: number;
  name: string;
  size: number;
  isNew: boolean;
}

const { size } = settings;
const code = settings.nested.code;

function item(id: number): Item {
  return { id, name: read('name'), size: settings.size, isNew: settings.isNew };
}

function total(items: readonly Item[]): number {
  let sum = 0;
  for (const it of items) if (it.isNew && it.name.length > 3) sum += it.size * it.id;
  return sum;
}

class Holder {
  name = read('name');
  #size = settings.size;
  label: string;
  constructor(store: Store) {
    this.label = store.name;
  }
  area(): number {
    return this.#size * this.#size + this.label.length;
  }
}

// What a check finds is what the declaration allows.
class Output {
  #parts: string[] = [];
  #later: (() => string)[] = [];
  push(part: string | (() => string)): void {
    if (typeof part === 'function') this.#later.push(part);
    else this.#parts.push(part);
  }
  end(): string {
    return this.#parts.join('') + this.#later.map((it) => it()).join('');
  }
}

function noted(all: ReturnType<typeof rows>): { id: number; note: string }[] {
  const found: { id: number; note: string }[] = [];
  for (const row of all) if (row.note !== null) found.push({ id: row.id, note: row.note });
  return found;
}

const inner = (all: string[]): string => all[0].split('').join(' ');

const first = (): string => settings.tags[0];
const beyond = (): string | undefined => settings.tags[5];
const text = (split: string) => settings.nested.code.split(')')[0] + split;

async function waited(): Promise<{ name: string }> {
  return { name: await later('name') };
}

export async function main(): Promise<void> {
  const items: Item[] = [];
  for (let id = 0; id < 5; id++) items.push(item(id));
  console.log(total(items), items[1]);

  // One that is left out is `undefined`.
  const others = { other: read('other') ?? 'none', depth: settings.missing?.depth, tag: settings.tags[9] };
  console.log(others, 'depth' in others, beyond(), first().toUpperCase());

  const shorthands = { size, code };
  console.log(shorthands, shorthands.size + 1, shorthands.code.length);

  const holder = new Holder(new Store());
  console.log(holder.name, holder.area(), new Store().size * 2);

  const names: string[] = [settings.name, settings.nested.code];
  names.push(read('name'));
  console.log(names.join('|'), names.map((it) => it.length));

  // `null` stays what it is.
  const notes = rows(3);
  const copies: { id: number; note: string | null }[] = [];
  for (const row of notes) copies.push({ id: row.id, note: row.note });
  console.log(copies, notes.map((row) => row.name).join());
  for (const row of notes) if (row.note === null) console.log({ id: row.id * 2 });

  console.log(await waited(), text('!'), String(text).includes('trioxide'));

  // The type of a value that can't be there, and a mark in a function that goes into another.
  const words = [read('name')];
  const listed: unknown[] = [];
  for (let at = 0; at < 2; at++) listed.push(words[at] ?? at, inner(settings.tags).length);
  console.log(listed);

  // Marks around the same code, and that start or end in the same place.
  const counts = [0, 0, 0, 0];
  counts[settings.size & 1] = settings.size;
  counts[settings.size - settings.size] += settings.nested.code.length;
  console.log(counts, [settings.tags[7] ?? 'no' + settings.name], [read('other') || read('name')]);

  const output = new Output();
  output.push(() => settings.name);
  output.push(read('name'));
  output.push(settings.name);
  console.log(output.end(), noted(notes));
}
