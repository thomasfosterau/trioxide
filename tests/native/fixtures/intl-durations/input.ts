// `Intl.DurationFormat` and the methods of `Intl.Locale` that Node 22 lacks. The output expected is
// Node 26's, but for calendars that ECMA-402 doesn't allow.

type Units = Partial<Record<(typeof UNITS)[number], number>>;

interface DurationFormat {
  format(duration: Units | string): string;
  formatToParts(duration: Units | string): { type: string; value: string; unit?: string }[];
  resolvedOptions(): Record<string, string | number>;
}

const UNITS = [
  'years', 'months', 'weeks', 'days', 'hours', 'minutes', 'seconds', 'milliseconds', 'microseconds', 'nanoseconds',
] as const;
const { DurationFormat } = Intl as unknown as {
  DurationFormat: { new (locale?: string | string[], options?: object): DurationFormat };
};

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log((error as Error).name);
  }
}

function durations(): void {
  const every: Units[] = [
    Object.fromEntries(UNITS.map((unit, index) => [unit, index + 1])),
    { hours: 1, minutes: 0, seconds: 30, milliseconds: 500 },
    { hours: -12, minutes: -34, nanoseconds: -5 },
    { minutes: 1234567, seconds: 5 },
  ];
  const options = [
    {},
    { style: 'long' },
    { style: 'narrow' },
    { style: 'digital' },
    { style: 'digital', fractionalDigits: 3, hours: '2-digit' },
    { style: 'long', hours: 'numeric' },
    { milliseconds: 'numeric', fractionalDigits: 2 },
  ];
  for (const locale of ['en', 'de', 'fr', 'fi', 'pl', 'ar-EG', 'ja', 'en-u-nu-deva'])
    for (const own of options) {
      const format = new DurationFormat(locale, own);
      console.log(locale, JSON.stringify(own), every.map((duration) => format.format(duration)));
    }
  const format = new DurationFormat('en', { style: 'digital', daysDisplay: 'always' });
  console.log(format.formatToParts({ hours: 7, seconds: 1, microseconds: 20 }), format.resolvedOptions());
  attempt(() => format.format({}));
  attempt(() => format.format({ hours: 1, minutes: -1 }));
  attempt(() => format.format({ hours: 1.5 }));
  attempt(() => new DurationFormat('en', { hours: 'numeric', minutes: 'long' }));
  attempt(() => new DurationFormat('en', { fractionalDigits: 10 }));
}

function locales(): void {
  const names = ['getCalendars', 'getCollations', 'getHourCycles', 'getTextInfo', 'getTimeZones', 'getWeekInfo'];
  for (const tag of ['de-AT', 'ar-EG', 'en-US-u-rg-gbzzzz', 'fa-IR', 'ja', 'en-u-fw-tue-hc-h11']) {
    const locale = new Intl.Locale(tag);
    const own = names.map((name) => JSON.stringify(Reflect.get(locale, name).call(locale)));
    console.log(tag, own.join(' ').replace('"islamic",', ''));
  }
}

export function main(): void {
  durations();
  locales();
}
