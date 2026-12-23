// `Intl.Locale`, `Intl.RelativeTimeFormat`, `Intl.DisplayNames` and `Intl.supportedValuesOf`.

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(String(error));
  }
}

function locales(): void {
  const locale = new Intl.Locale('de-u-kn', {
    calendar: 'islamicc',
    caseFirst: 'upper',
    collation: 'phonebk',
    hourCycle: 'h12',
    language: 'zh',
    numberingSystem: 'latn',
    numeric: false,
    region: 'tw',
  });
  console.log(locale, String(locale), JSON.stringify(locale));
  console.log(locale.baseName, locale.language, locale.script, locale.region, locale.calendar);
  console.log(locale.caseFirst, locale.collation, locale.hourCycle, locale.numeric, locale.numberingSystem);
  console.log(locale.maximize().toString(), new Intl.Locale('zh-Hant-TW-u-kn').minimize().toString());
  console.log(new Intl.Locale('und').maximize().baseName, new Intl.Locale(locale, { numeric: true }).numeric);
  // The getters of V8, which TypeScript has as methods.
  const names = ['calendars', 'collations', 'hourCycles', 'numberingSystems', 'textInfo', 'timeZones', 'weekInfo'];
  for (const tag of ['de-AT', 'ar-EG', 'en-US-u-rg-gbzzzz', 'fa-IR', 'zh-TW', 'ja', 'en-u-fw-tue-hc-h11'])
    console.log(tag, names.map((name) => JSON.stringify(Reflect.get(new Intl.Locale(tag), name))).join(' '));
  // A `Locale` is one of its own for every service.
  console.log(new Intl.NumberFormat(new Intl.Locale('de')).format(1234.5));
  console.log(Intl.getCanonicalLocales([new Intl.Locale('fr-u-kn-yes'), 'iw', 'de-u-ks-primary']));
  attempt(() => new Intl.Locale(''));
  attempt(() => new Intl.Locale(undefined as unknown as string));
  attempt(() => new Intl.Locale('en', { region: 'xxxx' }));
  attempt(() => new Intl.Locale('en', { hourCycle: 'h13' as 'h12' }));
  attempt(() => Intl.getCanonicalLocales('de-u-ca-gregorian'));
  attempt(() => Reflect.get(Intl.Locale.prototype, 'language', {}));
}

function relativeTimes(): void {
  const units: Intl.RelativeTimeFormatUnit[] = ['second', 'minutes', 'hour', 'day', 'week', 'month', 'quarters', 'year'];
  for (const locale of ['en', 'de', 'ar', 'pl', 'ja', 'fr-CA'])
    for (const options of [{}, { numeric: 'auto' }, { numeric: 'auto', style: 'narrow' }] as const) {
      const format = new Intl.RelativeTimeFormat(locale, options);
      console.log(locale, units.map((unit) => [-2, -1, -0, 0, 1, 2, 5].map((value) => format.format(value, unit)).join('; ')));
    }
  const format = new Intl.RelativeTimeFormat('es-u-nu-thai', { style: 'short' });
  console.log(format, format.resolvedOptions());
  console.log(format.formatToParts(-12345.678, 'day'));
  attempt(() => format.format(1, 'eon' as 'day'));
  attempt(() => format.format(Infinity, 'day'));
  attempt(() => new Intl.RelativeTimeFormat('en', { style: 'x' as 'long' }));
}

function displayNames(): void {
  const codes = {
    calendar: ['gregory', 'islamic-umalqura', 'roc'],
    currency: ['USD', 'jpy', 'XYZ'],
    dateTimeField: ['era', 'weekday', 'timeZoneName', 'hour'],
    language: ['en-GB', 'zh-Hans', 'zh-Hant-TW', 'sr-Latn', 'de-CH-1996', 'fr-Cyrl-BR', 'nds-NL', 'xx-US'],
    region: ['US', 'HK', 'BU', '419', 'QQ'],
    script: ['Latn', 'Hans', 'Aran', 'Qaaa'],
  } as const;
  for (const locale of ['en', 'fr', 'zh', 'hi'])
    for (const style of ['long', 'short'] as const)
      for (const type of Object.keys(codes) as (keyof typeof codes)[]) {
        const names = new Intl.DisplayNames(locale, { fallback: style === 'long' ? 'code' : 'none', style, type });
        console.log(locale, style, codes[type].map((code) => names.of(code)));
      }
  const standard = new Intl.DisplayNames('de-AT', { languageDisplay: 'standard', type: 'language' });
  console.log(standard, standard.of('de-AT'), standard.resolvedOptions());
  attempt(() => standard.of('en_US'));
  attempt(() => new Intl.DisplayNames('en', { type: 'region' }).of('USA'));
  attempt(() => new Intl.DisplayNames('en', {} as Intl.DisplayNamesOptions));
}

export function main(): void {
  locales();
  relativeTimes();
  displayNames();
  for (const key of ['calendar', 'collation', 'currency', 'numberingSystem', 'timeZone', 'unit'] as const)
    console.log(key, Intl.supportedValuesOf(key).join(' '));
  attempt(() => Intl.supportedValuesOf('x' as 'unit'));
}
