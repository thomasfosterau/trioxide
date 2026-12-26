// The values of `Temporal` in the formats of `Intl`. The output expected is Node 26's, but for the
// first and last dates that there are, which it can't write, and the narrow spaces in ranges, which
// are those of Node 22 for dates.

declare const Temporal: any;

type Value = { toLocaleString(locale?: string, options?: object): string };
interface Format {
  format(value: Value): string;
  formatToParts(value: Value): { type: string; value: string }[];
  formatRange(start: unknown, end: unknown): string;
  formatRangeToParts(start: unknown, end: unknown): { value: string; source: string }[];
}

function format(locale: string, options?: object): Format {
  return new Intl.DateTimeFormat(locale, options) as unknown as Format;
}

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).name;
  }
}

const zoned = Temporal.ZonedDateTime.from('2024-02-09T15:04:05.678[America/New_York]');
const local = zoned.toPlainDateTime().withCalendar('gregory');
const values: Record<string, Value & { add(duration: object): Value }> = {
  instant: zoned.toInstant(),
  dateTime: local,
  date: local.toPlainDate(),
  yearMonth: local.toPlainDate().toPlainYearMonth(),
  monthDay: local.toPlainDate().toPlainMonthDay(),
  time: local.toPlainTime(),
  zoned,
};
const optionsOf: object[] = [
  {},
  { dateStyle: 'full' },
  { timeStyle: 'long' },
  { dateStyle: 'medium', timeStyle: 'short' },
  { year: 'numeric', month: 'long' },
  { weekday: 'short', day: 'numeric' },
  { hour: 'numeric', minute: '2-digit', hour12: false },
  { hour: 'numeric', timeZoneName: 'short' },
  { month: 'short', hour: 'numeric' },
];

const dates = format('en-US', { dateStyle: 'medium', timeStyle: 'medium', timeZone: 'UTC' });
const { date, dateTime, time } = values;

function locales(): void {
  for (const locale of ['en-US', 'es', 'ko']) {
    for (const options of optionsOf) {
      console.log(locale, JSON.stringify(options));
      const own = format(locale, { timeZone: 'Asia/Tokyo', ...options });
      for (const [name, value] of Object.entries(values)) {
        console.log(' ', name, '|', attempt(() => value.toLocaleString(locale, options)), '|', attempt(() => own.format(value)));
      }
    }
  }
}

function parts(): void {
  console.log('parts');
  for (const name of ['yearMonth', 'time']) {
    console.log(dates.formatToParts(values[name]).map(({ type, value }) => `${type}=${value}`).join(';'));
  }
}

function ranges(): void {
  console.log('ranges');
  const later: Record<string, object> = {
    instant: { hours: 3 },
    dateTime: { hours: 3 },
    date: { days: 40 },
    yearMonth: { months: 2 },
    time: { hours: 3 },
  };
  for (const [name, duration] of Object.entries(later)) {
    const [start, end] = [values[name], values[name].add(duration)];
    console.log(name, '|', dates.formatRange(start, end), '|', dates.formatRange(start, start));
  }
  const pieces = format('en-US', { month: 'short', day: 'numeric' }).formatRangeToParts(date, date.add({ days: 40 }));
  console.log(pieces.map(({ value, source }) => `${source}=${value}`).join(';'));
}

function errors(): void {
  console.log('errors');
  console.log(attempt(() => dates.formatRange(date, dateTime)));
  console.log(attempt(() => dates.formatRange(date, 0)));
  console.log(attempt(() => format('en', { calendar: 'hebrew' }).format(date)));
  console.log(attempt(() => format('en').format(Temporal.PlainYearMonth.from('2024-02'))));
  console.log(attempt(() => format('en').format(Temporal.PlainDate.from('2024-02-09'))));
  console.log(attempt(() => zoned.toLocaleString('en', { timeZone: 'UTC' })));
  console.log(attempt(() => time.toLocaleString('en', { dateStyle: 'short' })));
}

function calendars(): void {
  console.log('calendars, zones and far dates');
  const iso = Temporal.PlainDate.from('2024-02-09');
  for (const calendar of ['hebrew', 'coptic', 'japanese', 'islamic-umalqura']) {
    const own = iso.withCalendar(calendar);
    const options = { calendar, dateStyle: 'long' };
    const all = [iso, own, own.toPlainYearMonth(), own.toPlainMonthDay()];
    console.log(calendar, '|', all.map((value) => value.toLocaleString('en', options)).join(' | '));
  }
  for (const zone of ['+05:30', '-01:00', '+00:00', 'Asia/Calcutta', 'UTC']) {
    const own = zoned.withTimeZone(zone);
    console.log(zone, '|', own.toLocaleString('en'), '|', own.toLocaleString('en', { timeStyle: 'full' }));
  }
  const far = format('en', { calendar: 'gregory', year: 'numeric', month: 'long', day: 'numeric' });
  console.log(far.format(Temporal.PlainDate.from('+275760-09-13')), '|', far.format(Temporal.PlainDate.from('-271821-04-19')));
}

function durations(): void {
  console.log('durations');
  const duration = Temporal.Duration.from('P1Y2M3W4DT5H6M7.008009S');
  for (const [locale, style] of [['en', 'long'], ['de', 'short'], ['ja', 'narrow'], ['en', 'digital']]) {
    console.log(duration.toLocaleString(locale, { style }), '|', duration.negated().toLocaleString(locale, { style }));
  }
  const { DurationFormat } = Intl as unknown as { DurationFormat: { new (locale: string): Format } };
  console.log(new DurationFormat('en').format(duration) === duration.toLocaleString('en'));
}

export function main(): void {
  locales();
  parts();
  ranges();
  errors();
  calendars();
  durations();
}
