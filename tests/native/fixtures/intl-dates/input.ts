// `Intl.DateTimeFormat` and the locale methods of dates.

const TIME = Date.UTC(2026, 11, 3, 15, 4, 5, 678);

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(String(error));
  }
}

function format(locales: string | string[], options: Intl.DateTimeFormatOptions, time = TIME): string {
  return new Intl.DateTimeFormat(locales, { timeZone: 'UTC', ...options }).format(time);
}

function styles(): void {
  const lengths = ['full', 'long', 'medium', 'short'] as const;
  for (const locale of ['en-US', 'en-AU', 'de', 'fr-CA', 'ja', 'ar-EG', 'he', 'hi', 'th', 'zh-Hant', 'fa', 'bg'])
    for (const length of lengths)
      console.log(locale, length, format(locale, { dateStyle: length }), '|', format(locale, { timeStyle: length }));
  for (const length of lengths) console.log(format('es', { dateStyle: length, timeStyle: 'short' }));
}

function components(): void {
  const every: Intl.DateTimeFormatOptions[] = [
    {},
    { year: 'numeric' },
    { month: 'long' },
    { month: 'narrow', day: '2-digit' },
    { year: '2-digit', month: '2-digit', day: '2-digit' },
    { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' },
    { weekday: 'short', hour: 'numeric' },
    { era: 'short', year: 'numeric', month: 'short' },
    { hour: 'numeric', minute: 'numeric' },
    { hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3 },
    { minute: 'numeric', second: 'numeric' },
    { hour: 'numeric', dayPeriod: 'long' },
    { hour: 'numeric', hour12: false },
    { hour: 'numeric', hourCycle: 'h11', minute: '2-digit' },
    { month: 'long', day: 'numeric', hour: 'numeric', timeZoneName: 'short' },
  ];
  for (const options of every)
    console.log(JSON.stringify(options), ['en', 'de', 'ko', 'pl', 'hu', 'ar'].map((l) => format(l, options)).join(' | '));
  console.log(format('en-u-ca-buddhist-nu-thai-hc-h23', { dateStyle: 'long', timeStyle: 'short' }));
  console.log(format('en', { numberingSystem: 'hanidec', calendar: 'roc' }));
}

function calendars(): void {
  // Node 22 has these two, which ECMA-402 no longer allows.
  const names = Intl.supportedValuesOf('calendar').filter((name) => !/^islamic(-rgsa)?$/.test(name));
  for (const calendar of names)
    for (const time of [TIME, 0, Date.UTC(1868, 9, 23), Date.UTC(1582, 9, 14)])
      console.log(calendar, format('en', { calendar, dateStyle: 'full' }, time), format('en', { calendar }, time));
  console.log(format('ja-JP-u-ca-japanese', { dateStyle: 'full' }), format('ja-JP-u-ca-japanese', { dateStyle: 'short' }));
  console.log(format('zh-u-ca-chinese', { dateStyle: 'full' }), format('he-u-ca-hebrew', { dateStyle: 'long' }));
  console.log(format('zh-u-ca-chinese', { dateStyle: 'long' }, Date.UTC(2023, 2, 25)));
  console.log(format('fa-IR', { month: 'long', day: 'numeric' }), format('ar-SA-u-ca-islamic-umalqura', { dateStyle: 'long' }));
}

function zones(): void {
  const kinds = ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric'] as const;
  const summer = Date.UTC(2026, 6, 1);
  for (const timeZone of ['America/New_York', 'Europe/London', 'Asia/Kolkata', 'Australia/Lord_Howe', 'UTC', '+05:30'])
    for (const timeZoneName of kinds)
      console.log(
        timeZone,
        timeZoneName,
        format('en', { timeZone, timeZoneName }),
        format('en-GB', { timeZone, timeZoneName, hour: 'numeric' }, summer),
        format('de', { timeZone, timeZoneName }, summer),
      );
  // The hour that repeats when summer time ends, and the one that it skips.
  for (const time of [Date.UTC(2026, 10, 1, 5, 30), Date.UTC(2026, 10, 1, 6, 30), Date.UTC(2026, 2, 8, 7)])
    console.log(format('en-US', { timeZone: 'America/New_York', timeStyle: 'long' }, time));
  console.log(new Intl.DateTimeFormat('en', { timeZone: 'asia/calcutta' }).resolvedOptions().timeZone);
}

function parts(): void {
  const formatter = new Intl.DateTimeFormat('en-US', {
    dateStyle: 'full',
    timeStyle: 'long',
    timeZone: 'America/Chicago',
  });
  // Node 22 has narrow spaces in the parts, but not in the text.
  console.log(formatter.formatToParts(TIME).map(({ type, value }) => [type, value.replace('\u202f', ' ')]));
  console.log(new Intl.DateTimeFormat('zh-u-ca-chinese', { timeZone: 'UTC' }).formatToParts(TIME));
  console.log(formatter.resolvedOptions());
  const options = { hour: 'numeric', minute: '2-digit', month: 'short', timeZone: 'UTC' } as const;
  console.log(new Intl.DateTimeFormat('de', options).resolvedOptions());
  const { format: bound } = formatter;
  console.log([0, TIME].map((time) => bound(time)), bound === formatter.format);
  console.log(Object.prototype.toString.call(formatter), Intl.DateTimeFormat.length, bound.name === '');
  console.log(Intl.DateTimeFormat.supportedLocalesOf(['de-AT', 'xx', 'en-u-ca-roc']));
}

function ranges(): void {
  const options: Intl.DateTimeFormatOptions[] = [
    {},
    { month: 'short', day: 'numeric' },
    { year: 'numeric', month: 'long' },
    { dateStyle: 'full' },
    { dateStyle: 'medium', timeStyle: 'short' },
    { timeStyle: 'medium' },
    { hour: 'numeric' },
    { hour: 'numeric', minute: '2-digit', hourCycle: 'h11' },
    { hour: 'numeric', dayPeriod: 'short' },
    { era: 'short', year: 'numeric' },
  ];
  // A few seconds, minutes, hours, days, months and years later, and a day before.
  const steps = [0, 5e3, 6e5, 3.6e6, 2.88e7, 8.64e7, 5.184e9, 6.3072e10, -8.64e7];
  for (const locale of ['en', 'de', 'ja', 'fr', 'ar-EG', 'ja-u-ca-japanese', 'he-u-ca-hebrew'])
    for (const own of options) {
      const formatter = new Intl.DateTimeFormat(locale, { timeZone: 'UTC', ...own });
      console.log(locale, JSON.stringify(own), steps.map((step) => formatter.formatRange(TIME, TIME + step)));
    }
  const formatter = new Intl.DateTimeFormat('en', { dateStyle: 'long', timeStyle: 'short', timeZone: 'UTC' });
  for (const step of [3.6e6, 8.64e7]) console.log(formatter.formatRangeToParts(TIME, TIME + step));
  attempt(() => formatter.formatRange(TIME, NaN));
  attempt(() => Reflect.apply(formatter.formatRange, formatter, [TIME]));
}

function dates(): void {
  const date = new Date(TIME);
  const timeZone = 'Europe/Paris';
  console.log(date.toLocaleString('fr', { timeZone }), date.toLocaleString('en-US', { timeZone }));
  console.log(date.toLocaleDateString('fr', { timeZone }), date.toLocaleTimeString('fr', { timeZone }));
  console.log(date.toLocaleDateString('en', { timeZone, hour: 'numeric' }));
  console.log(date.toLocaleTimeString('en', { timeZone, weekday: 'long' }));
  console.log(new Date(NaN).toLocaleString('de'), new Date(NaN).toLocaleDateString());
}

function errors(): void {
  const date = new Date(TIME);
  attempt(() => new Intl.DateTimeFormat('en', { timeZone: 'Mars/Olympus' }));
  attempt(() => new Intl.DateTimeFormat('en', { timeZone: '+25:00' }));
  attempt(() => new Intl.DateTimeFormat('en', { dateStyle: 'long', year: 'numeric' }));
  attempt(() => new Intl.DateTimeFormat('en', { fractionalSecondDigits: 4 as 3 }));
  attempt(() => new Intl.DateTimeFormat('en', { month: 'tiny' as 'long' }));
  attempt(() => new Intl.DateTimeFormat('en', { calendar: 'x' }));
  attempt(() => new Intl.DateTimeFormat('en').format(NaN));
  attempt(() => new Intl.DateTimeFormat('en').format(8.65e15));
  attempt(() => date.toLocaleDateString('en', { timeStyle: 'short' }));
  attempt(() => date.toLocaleTimeString('en', { dateStyle: 'short' }));
  attempt(() => new Intl.DateTimeFormat('e'));
  attempt(() => Reflect.apply(Intl.DateTimeFormat.prototype.formatToParts, {}, []));
}

export function main(): void {
  styles();
  components();
  calendars();
  zones();
  parts();
  ranges();
  dates();
  errors();
}
