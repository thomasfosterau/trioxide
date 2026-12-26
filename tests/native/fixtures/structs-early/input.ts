// Constants that functions use before they have their object, and those that throw for that.

interface Node { value: number; next: Node | undefined; visit(): number }
interface Effect { flags: number; runs: number; notify(): void }
function effect(run: () => void): Effect {
  const it: Effect = { flags: 2, runs: 0, notify: () => { it.runs += 1; run(); } };
  it.notify();
  return it;
}
class Counter { constructor(readonly start: number, readonly next: () => number) {} }
function counter(start: number): Counter {
  const it: Counter = new Counter(start, () => it.start + 1);
  return it;
}
function tooEarly(): string {
  const read = (): number => box.value;
  let said = '';
  try { said += read(); } catch (error) { said += (error as Error).name + ': ' + (error as Error).message; }
  const box = { value: 4, read };
  return said + ' ' + box.read();
}
function within(): string {
  const call = (f: () => number): number => f();
  try { const box: { value: number } = { value: call(() => box.value) }; return String(box.value); }
  catch (error) { return (error as Error).message; }
}
const readTop = (): number => top.length;
let first = '';
try { first += readTop(); } catch (error) { first = (error as Error).message; }
const top: number[] = [1, 2, 3];
export function main(): void {
  let seen = 0;
  const e = effect(() => { seen += 1; });
  for (let i = 0; i < 5; i++) e.notify();
  console.log(seen, e.runs, e.flags);
  const c = counter(5);
  console.log(c.next(), c.start);
  console.log(tooEarly()); console.log(within()); console.log(first, readTop());
  const effects: Effect[] = [];
  for (let i = 0; i < 3; i++) effects.push(effect(() => { seen += i; }));
  for (const it of effects) it.notify();
  console.log(seen, effects.map((it) => it.runs).join());
}
