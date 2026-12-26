// Node 22 has no `Temporal`: expected.txt has what the polyfill and Chromium print.

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).name;
  }
}

function plain(): void {
  const date = Temporal.PlainDate.from('2024-01-31');
  console.log(String(date), date.dayOfWeek, date.weekOfYear, date.inLeapYear, date.daysInMonth);
  console.log(String(date.add({ months: 1 })), attempt(() => date.add({ months: 1 }, { overflow: 'reject' })));
  console.log(String(date.until('2025-03-01', { largestUnit: 'years' })), Temporal.PlainDate.compare(date, '2024-02-01'));
  console.log(String(new Temporal.PlainTime(23, 59, 59, 999).add({ milliseconds: 1 })));
  console.log(String(Temporal.PlainTime.from('12:34:56.789').round({ smallestUnit: 'minute', roundingIncrement: 15 })));
  console.log(String(date.toPlainDateTime('08:30').with({ month: 2 })));
  console.log(String(Temporal.PlainYearMonth.from('2024-02').subtract({ years: 1 })), String(date.toPlainMonthDay()));
  console.log(attempt(() => Temporal.PlainDate.from('2023-02-29')), attempt(() => new Temporal.PlainDate(2024, 13, 1)));
}

function durations(): void {
  const duration = Temporal.Duration.from({ hours: 49, minutes: 90, seconds: 1.0 });
  console.log(String(duration), String(duration.round({ largestUnit: 'days' })), duration.total('hours'));
  console.log(String(duration.negated()), duration.sign, JSON.stringify({ duration }));
  console.log(duration.total({ unit: 'months', relativeTo: '2024-02-01' }));
  console.log(attempt(() => Temporal.Duration.from({ hours: 1, minutes: -1 })), attempt(() => +duration));
}

function zones(): void {
  const before = Temporal.ZonedDateTime.from('2024-03-30T12:00[Europe/Berlin]');
  const after = before.add({ days: 1 });
  console.log(String(before), String(after), after.hoursInDay);
  console.log(String(before.until(after)), String(before.until(after, { largestUnit: 'days' })));
  console.log(String(before.getTimeZoneTransition('next')), String(after.withTimeZone('America/New_York')));
  // A time that doesn't exist, and one that happens twice.
  console.log(String(Temporal.PlainDateTime.from('2024-03-31T02:30').toZonedDateTime('Europe/Berlin')));
  const twice = Temporal.PlainDateTime.from('2024-10-27T02:30');
  for (const disambiguation of ['earlier', 'later', 'reject'] as const) {
    console.log(attempt(() => twice.toZonedDateTime('Europe/Berlin', { disambiguation })));
  }
  // Rules that end long after the data's last transition.
  console.log(String(Temporal.Instant.from('2100-07-01T00:00Z').toZonedDateTimeISO('Australia/Hobart')));
  console.log(attempt(() => before.withTimeZone('Mars/Olympus')));
}

function instants(): void {
  const instant = Temporal.Instant.fromEpochMilliseconds(1_700_000_000_123);
  console.log(String(instant), instant.epochNanoseconds, instant.toString({ smallestUnit: 'second', timeZone: 'Asia/Kolkata' }));
  console.log(String(instant.round('hour')), String(instant.since('2023-11-14T00:00Z')));
  const now = Temporal.Now.instant();
  console.log(Math.abs(now.epochMilliseconds - Date.now()) < 10_000, Temporal.Now.timeZoneId().length > 0);
  console.log(new Date(now.epochMilliseconds).getTime() === now.epochMilliseconds);
  console.log(String(new Date(0).toTemporalInstant()));
}

function calendars(): void {
  const date = Temporal.PlainDate.from('2024-02-10');
  for (const calendar of ['hebrew', 'chinese', 'japanese', 'islamic-civil', 'buddhist']) {
    const { era, year, monthCode, day } = date.withCalendar(calendar);
    console.log(calendar, era, year, monthCode, day);
  }
  const leap = Temporal.PlainDate.from({ calendar: 'hebrew', year: 5784, monthCode: 'M05L', day: 10 });
  console.log(String(leap), leap.monthsInYear, String(leap.add({ years: 1 })));
}

/** What `temporal_rs` allows and ECMA-262 doesn't, or the other way around. Chromium, which uses it too, prints
 * something else here; Test262 agrees with expected.txt. */
function strictness(): void {
  console.log(attempt(() => Temporal.PlainTime.from('120100')), attempt(() => Temporal.PlainTime.from('1130')));
  console.log(attempt(() => Temporal.PlainDate.from('2025-01-01[Bad/IANA/00]')));
  console.log(attempt(() => Temporal.PlainDate.from('2025-01-01[u-ca=islamic]')));
  console.log(attempt(() => Temporal.Duration.from('P1M2M')), attempt(() => Temporal.Duration.from('P18446744073709551615D')));
  console.log(attempt(() => Temporal.PlainDate.from({ year: 1e9, day: 1 } as never)));
  console.log(attempt(() => Temporal.PlainMonthDay.from({ year: 1e15 + 4, monthCode: 'M02', day: 30 })));
}

export function main(): void {
  plain();
  durations();
  zones();
  instants();
  calendars();
  // The only thing here that needs the locales' data.
  console.log(Temporal.PlainDate.from('2024-01-31').toLocaleString());
  strictness();
  console.log(Object.prototype.toString.call(Temporal), Temporal.PlainDate.length, attempt(() => Temporal.PlainDate.from('2024-01-01').valueOf()));
}
