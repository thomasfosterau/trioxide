// Values whose types say that they are Dates, which get Rust types from their methods.

class Entry {
  constructor(
    readonly name: string,
    public at: Date,
    public until: Date | null = null,
  ) {}
  length(): number {
    return this.until === null ? Infinity : this.until.getTime() - this.at.getTime();
  }
}

/** A Date whose own methods win. */
class Later extends Date {
  override getTime(): number {
    return super.getTime() + 1000;
  }
  override getFullYear(): number {
    return 1;
  }
  override toISOString(): string {
    return `later ${super.toISOString()}`;
  }
}

function parts(d: Date): string {
  const local = [d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds()];
  const utc = [d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCDay(), d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds()];
  return `${local.join()} ${utc.join()} ${d.getTimezoneOffset()} ${d.getTime()} ${d.valueOf()}`;
}

function iso(d: Date): string {
  try {
    const text = d.toISOString();
    return text.padEnd(28, '.') + text.length;
  } catch (error) {
    return String(error);
  }
}

function year(d: Date): number {
  return d.getFullYear() * 2;
}

function addDays(d: Date, days: number): Date {
  const next = new Date(d.getTime());
  next.setDate(next.getDate() + days);
  return next;
}

function compare(a: Date, b: Date): string {
  return [a < b, a <= b, a > b, a >= b, a === b, +a - +b, a.getTime() === b.getTime()].join();
}

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

const parse = (text: string): any => JSON.parse(text);

export function main() {
  const day = new Date(1709210096789);
  for (const time of [1709210096789, 0, -0, -1, 1.9, -1.9, NaN, Infinity, 8.64e15, -8.64e15, 8.64e15 + 1, -62198755200000, 253402300800000, -62167219200000]) {
    const date = new Date(time);
    console.log(parts(date), iso(date));
    console.log(Object.is(date.getTimezoneOffset(), 0), Object.is(date.getTime(), 0));
  }

  const entries = [3, 1, 2].map((it) => new Entry(`e${it}`, addDays(day, it), it === 2 ? null : addDays(day, it * 40)));
  entries.sort((a, b) => a.at.getTime() - b.at.getTime());
  console.log(entries.map((it) => `${it.name} ${it.at.getDate()} ${it.length()}`).join('; '));
  entries.sort((a, b) => (a.at < b.at ? 1 : -1));
  console.log(entries.map((it) => it.name).join());

  const same = new Date(day.getTime());
  console.log(compare(day, same), compare(day, addDays(day, 1)), compare(day, new Date(NaN)));

  const later = new Later(day.getTime());
  console.log(year(later), iso(later), later.getTime() - day.getTime(), later.getMonth(), compare(later, day));

  // Methods of one object, and of all.
  const own = new Date(5);
  own.getTime = () => 6;
  console.log(own.getTime() + 1, own.valueOf() + 1, own < new Date(6), addDays(own, 0).getTime());
  own.valueOf = () => 100;
  console.log(own > new Date(50), +own);

  const missing: Date = parse('null');
  attempt(() => year(missing));
  attempt(() => iso(missing));
  const wrong: Date = parse('{"at": 1}');
  // Node names the parameter in the message, and compiled code what was passed.
  try {
    year(wrong);
  } catch (error) {
    console.log((error as Error).name);
  }
  const entry = new Entry('last', new Date(7));
  attempt(() => entry.until!.getTime());
  entry.until = new Date(17);
  console.log(entry.length(), new Date(parse('8')).getTime(), new Date(parse('"2020-01-01"')).getFullYear());

  let maybe: Date | undefined;
  console.log(maybe?.getTime() ?? 'none');
  maybe = new Date(3);
  console.log(maybe?.getTime() ?? 'none', maybe && maybe.getTime() * 2, typeof maybe, maybe instanceof Date);
}
