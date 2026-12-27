/** Code that goes through the names of an object's properties, as when it looks for changes. */
import { changes, hasChanged, makeResult, pairs, reduce, show, type State } from './state.js';

interface Snapshot {
  id: number;
  name: string;
  items: number[];
}

function makeSnapshot(id: number, name: string, items: number[]): Snapshot {
  return { id, name, items };
}

/** As in stores that tell components what they selected. */
function shallow(a: Snapshot, b: Snapshot): boolean {
  if (Object.is(a, b)) return true;
  const keysA = Object.keys(a) as (keyof Snapshot)[];
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (!Object.prototype.hasOwnProperty.call(b, key) || !Object.is(a[key], b[key])) return false;
  }
  return true;
}

function allSame(a: Snapshot, b: Snapshot): boolean {
  return Object.keys(a).every((key) => Object.is(a[key as 'id'], b[key as 'id']));
}

/** Objects without the same properties each stay as they are. */
interface Loose {
  a?: number;
  b?: number;
}

function differs(a: Loose, b: Loose): boolean {
  return Object.keys(a).some((key) => a[key as 'a'] !== b[key as 'a']);
}

/** So do those that get others later. */
function totals(names: string[]): string {
  const counts: Record<string, number> = { first: 0, second: 0 };
  for (const name of names) counts[name] = (counts[name] ?? 0) + 1;
  let text = '';
  for (const key of Object.keys(counts)) text += `${key}=${counts[key]} `;
  return text;
}

/** Loops that stop early. */
function firstText(it: Snapshot): string {
  for (const key of Object.keys(it) as (keyof Snapshot)[]) {
    const value = it[key];
    if (typeof value !== 'string') continue;
    return `${key}: ${value}`;
  }
  return 'none';
}

/** What happens before a condition stays before it. */
function inOrder(log: string[], isOn: boolean): string {
  const note = (text: string): string => {
    log.push(text);
    return text;
  };
  const check = (): boolean => {
    log.push('test');
    return isOn;
  };
  const made = { a: note('a'), ...(check() && { b: note('b') }), c: note('c') };
  return JSON.stringify(made);
}

export function main(): void {
  let previous = makeResult(0);
  for (let step = 1; step < 8; step++) {
    const result = makeResult(step);
    console.log(step, hasChanged(result, previous), changes(result, previous).join());
    previous = result;
  }

  const items = [1, 2];
  const one = makeSnapshot(0, 'one', items);
  console.log(shallow(one, one), shallow(one, makeSnapshot(0, 'one', items)));
  console.log(shallow(one, makeSnapshot(-0, 'one', items)), shallow(one, makeSnapshot(0, 'two', items)));
  console.log(shallow(one, makeSnapshot(0, 'one', [1, 2])));
  console.log(shallow(makeSnapshot(NaN, '', items), makeSnapshot(NaN, '', items)));
  console.log(allSame(one, makeSnapshot(0, 'one', items)), allSame(one, makeSnapshot(1, 'one', items)));

  console.log(differs({ a: 1 }, { a: 1, b: 2 }), differs({ a: 1, b: 2 }, { a: 1 }), differs({}, { a: 1 }));
  console.log(totals(['second', 'third', 'second']));
  console.log(firstText(one), pairs({ x: 1, y: 1, label: 'here' }), pairs({ x: 1, y: 2, label: '' }));

  let state: State = { data: undefined, error: 'none', status: 'pending', updates: 0 };
  for (const action of [
    { data: 'a', manual: true },
    { data: 'b', manual: false },
    { data: 'c', manual: true, times: 9 },
  ]) {
    state = reduce(state, action);
    console.log(show(state));
  }
  const log: string[] = [];
  console.log(inOrder(log, true), inOrder(log, false), log.join());
}
