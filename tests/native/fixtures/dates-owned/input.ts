// Dates that typed code makes, which are only objects once something needs one.
class Span {
  readonly from: Date;
  to: Date;
  seen: Date | null = null;
  constructor(from: Date, to: Date) {
    this.from = from;
    this.to = to;
  }
  days(): number {
    return (this.to.getTime() - this.from.getTime()) / 86_400_000;
  }
  see(at: Date): void {
    if (this.seen === null || this.seen < at) this.seen = at;
  }
}

function addDays(date: Date, days: number): Date {
  return new Date(date.getTime() + days * 86_400_000);
}

function later(a: Date, b: Date): Date {
  return a > b ? a : b;
}

function find(spans: Span[], days: number): Date | undefined {
  for (const span of spans) if (span.days() === days) return span.from;
  return undefined;
}

function describe(it: unknown): string {
  if (it instanceof Date) return `date ${it.toISOString()}`;
  return typeof it;
}

class Holiday extends Date {
  getTime(): number {
    return 42;
  }
}

export function main() {
  const start = new Date(1_600_000_000_000);
  const spans: Span[] = [];
  for (let i = 1; i <= 4; i++) spans.push(new Span(addDays(start, i), addDays(start, i * 3)));
  const out: unknown[] = spans.map((it) => it.days());
  const first = spans[0]!;

  // The same object each time, whatever made it one.
  const from = first.from;
  out.push(from === first.from, from === spans[1]!.from, from == addDays(start, 1));
  const kept: unknown[] = [from, first.from];
  out.push(kept[0] === kept[1], kept.indexOf(from), new Set<unknown>([from, first.from]).size);
  (from as Date & { note?: string }).note = "hi";
  out.push((first.from as Date & { note?: string }).note, Object.keys(first.from));

  // What changes the object changes what typed code sees.
  first.to.setTime(0);
  out.push(first.to.getTime(), first.days() < 0, first.to.toISOString());
  const alias = first.to;
  alias.setUTCFullYear(2001);
  out.push(first.to.getUTCFullYear());

  // null, undefined and assignments.
  first.see(start);
  first.see(addDays(start, 2));
  first.see(addDays(start, 1));
  out.push(first.seen?.toISOString(), find(spans, 99), find(spans, 4)?.getTime(), first.seen ? "set" : "not");
  let current = start;
  for (const span of spans) current = later(current, span.to);
  out.push(current.toISOString(), current === spans[3]!.to);
  first.seen = null;
  out.push(first.seen === null, String(find(spans, 98)));

  // Conversions.
  out.push(describe(from), typeof from, `${+from}`, from.valueOf() - 1, JSON.stringify({ from }));
  out.push(JSON.stringify(first), start < from, start <= start, start >= from, from > start);
  out.push(String(from).length > 10, from + "" === from.toString());

  // Dates without a time.
  const none = new Date(NaN);
  out.push(none.getTime(), none.getFullYear(), none < start, none >= start, isNaN(none.getTime()));
  try {
    none.toISOString();
  } catch (error) {
    out.push((error as Error).name, (error as Error).message);
  }
  out.push(new Date(1.9).getTime(), new Date(-1.9).getTime(), new Date(8.64e15 + 1).getTime());
  out.push(new Date("2020-01-02T03:04:05Z").getTime(), Object.is(new Date(-0).getTime(), 0));

  // Closures, and a class that extends Date.
  const wait = new Date(5);
  const read = () => wait.getTime();
  out.push(read(), read() + 1);
  const holiday = new Span(new Holiday(7), new Holiday(9));
  out.push(holiday.days(), holiday.from.valueOf(), holiday.from instanceof Holiday);
  return out;
}
