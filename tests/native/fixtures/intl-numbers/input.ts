// Intl.NumberFormat, Intl.PluralRules and toLocaleString of numbers.
function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(`${(error as Error).name}: ${(error as Error).message}`);
  }
}

const loose = <T>(value: unknown): T => value as T;

/** The same numbers every time. */
function random(seed: number): (limit: number) => number {
  let state = seed;
  return (limit) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return (state >>> 8) % limit;
  };
}

/** Formats with random options, in locales that differ in how they write numbers. */
function mixed(): void {
  const next = random(7);
  const pick = <T>(list: readonly T[]): T => list[next(list.length)]!;
  const locales = ['en', 'en-IN', 'en-DE', 'de', 'de-AT', 'de-CH', 'fr', 'fr-CH', 'es', 'es-MX', 'pt', 'pt-PT', 'it', 'nl', 'sv', 'nb', 'da', 'fi', 'pl', 'cs', 'ru', 'uk', 'tr', 'ar-EG', 'he', 'fa', 'hi', 'bn', 'th', 'ja', 'ko', 'zh', 'zh-TW', 'sr-Latn', 'sl', 'cy', 'ga', 'en-u-nu-thai', 'ar-u-nu-latn'];
  const values = [0, -0, 1, 2, 3, 5, 21, 999, 1000, 1500, -1234.567, 12345.678, 999999, 1e6, 2e6, -1e9, 123456789012, 1e15, 0.1, 0.00012345, 0.5, 1.005, NaN, Infinity, 2.5];
  const units = ['meter', 'kilometer', 'kilometer-per-hour', 'liter', 'byte', 'megabyte-per-second', 'percent', 'day', 'month', 'celsius', 'mile-per-gallon', 'acre-per-day', 'second'];
  for (let index = 0; index < 1200; index++) {
    const locale = locales[index % locales.length]!;
    const style = pick(['decimal', 'percent', 'currency', 'unit'] as const);
    const options: Intl.NumberFormatOptions = { style };
    if (style === 'currency') {
      options.currency = pick(['USD', 'EUR', 'JPY', 'GBP', 'INR', 'CHF', 'BHD', 'BRL', 'SEK']);
      options.currencyDisplay = pick(['code', 'symbol', 'symbol', 'narrowSymbol']);
      if (next(3) === 0) options.currencySign = 'accounting';
      if (next(5) === 0 && locale !== 'en-DE') options.currencyDisplay = 'name';
    }
    if (style === 'unit') {
      options.unit = pick(units);
      options.unitDisplay = pick(['short', 'narrow', 'long']);
    }
    if (next(3) === 0) options.notation = pick(['compact', 'compact', 'scientific', 'engineering']);
    if (next(2) === 0) options.compactDisplay = 'long';
    if (next(4) === 0) options.signDisplay = pick(['never', 'always', 'exceptZero', 'negative']);
    if (next(5) === 0) options.useGrouping = pick([false, true, 'always', 'min2']);
    if (next(6) === 0) options.maximumFractionDigits = pick([0, 1, 2, 4]);
    if (next(8) === 0) options.maximumSignificantDigits = pick([1, 3, 5]);
    if (next(8) === 0) options.roundingPriority = pick(['morePrecision', 'lessPrecision']);
    if (next(8) === 0) options.roundingMode = pick(['ceil', 'floor', 'expand', 'trunc', 'halfCeil', 'halfFloor', 'halfTrunc', 'halfEven']);
    if (next(12) === 0) options.trailingZeroDisplay = 'stripIfInteger';
    // Without these, Node 22 gives such numbers the digits of the currency, which ECMA-402 no longer does.
    if (style === 'currency' && options.notation) {
      options.minimumFractionDigits = 0;
      options.maximumFractionDigits ??= 2;
    }
    const [start, end] = [pick(values), pick(values)];
    const format = new Intl.NumberFormat(locale, options);
    const isRange = next(4) === 0 && !Number.isNaN(start) && !Number.isNaN(end);
    console.log(locale, JSON.stringify(options), isRange ? format.formatRange(start, end) : format.format(start));
  }
}

function parts(): void {
  const show = (format: Intl.NumberFormat, value: number): void =>
    console.log(format.formatToParts(value).map(({ type, value }) => `${type}=${value}`).join('|'));
  show(new Intl.NumberFormat('en', { style: 'currency', currency: 'USD', currencySign: 'accounting' }), -1234.5);
  show(new Intl.NumberFormat('de', { style: 'unit', unit: 'kilometer-per-hour', unitDisplay: 'long' }), 1234.5);
  show(new Intl.NumberFormat('sv', { notation: 'engineering' }), -0.00012345);
  show(new Intl.NumberFormat('fr', { notation: 'compact', compactDisplay: 'long' }), 1000);
  show(new Intl.NumberFormat('ar-EG'), -1234.5);
  show(new Intl.NumberFormat('en', { style: 'percent', signDisplay: 'always' }), 0.256);
  const dollars = new Intl.NumberFormat('en', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });
  console.log(dollars.formatRangeToParts(3, 5), dollars.formatRange(3, 3.2), dollars.formatRangeToParts(-1, 2));
  console.log(dollars, dollars.format === dollars.format, [1, 2].map(dollars.format), dollars.format.name, dollars.format.length);
}

function options(): void {
  const resolve = (locale: string, options?: Intl.NumberFormatOptions): unknown => new Intl.NumberFormat(locale, options).resolvedOptions();
  attempt(() => resolve('de'));
  attempt(() => resolve('en', { style: 'currency', currency: 'jpy', currencySign: 'accounting', notation: 'compact' }));
  attempt(() => resolve('en', { style: 'unit', unit: 'kilometer-per-hour', maximumSignificantDigits: 3, roundingMode: 'ceil' }));
  attempt(() => resolve('ar-EG-u-nu-latn', { numberingSystem: 'thai', roundingPriority: 'morePrecision' }));
  attempt(() => resolve('ar-EG-u-nu-latn', { useGrouping: false, roundingIncrement: 5, maximumFractionDigits: 2, minimumFractionDigits: 2 }));
  attempt(() => resolve('en', { style: 'currency' }));
  attempt(() => resolve('en', { style: 'unit' }));
  attempt(() => resolve('en', { style: 'unit', unit: 'parsec' }));
  attempt(() => resolve('en', { currency: 'xx' }));
  attempt(() => resolve('en', { minimumFractionDigits: 101 }));
  attempt(() => resolve('en', { minimumFractionDigits: 5, maximumFractionDigits: 2 }));
  attempt(() => resolve('en', { roundingIncrement: loose(3) }));
  attempt(() => resolve('en', { roundingIncrement: 5, maximumSignificantDigits: 2 }));
  attempt(() => resolve('en', { useGrouping: loose('x') }));
  attempt(() => resolve('en', { numberingSystem: 'x' }));
  attempt(() => resolve('en', loose(null)));
  attempt(() => new Intl.NumberFormat('en').formatRange(NaN, 1));
  attempt(() => new Intl.NumberFormat('en').formatRange(1, loose(undefined)));
  attempt(() => new Intl.NumberFormat('en').format(loose(Symbol())));
  attempt(() => Intl.NumberFormat.supportedLocalesOf(['de', 'xx']));
}

function values(): void {
  const { format } = new Intl.NumberFormat('en', { maximumFractionDigits: 6 });
  for (const value of ['123456789012345678901234567890.123456', '0x10', '0b101', 'abc', '  1e3 ', '-Infinity', '-0', '', 12345678901234567890123n])
    console.log(format(loose(value)));
  console.log((1234.5).toLocaleString('de'), (1234.5).toLocaleString(), (0.256).toLocaleString('fr', { style: 'percent' }));
  console.log((12345678901234567890n).toLocaleString('de'), [1.5, 1234.5].toLocaleString('de', { minimumFractionDigits: 2 }));
}

function plurals(): void {
  const numbers = [0, 1, 2, 3, 4, 5, 6, 8, 11, 12, 21, 22, 100, 101, 1.5, 1e6, NaN];
  for (const locale of ['en', 'fr', 'ar', 'pl', 'ru', 'cy', 'ja', 'lt', 'pt', 'pt-PT', 'ga', 'sr-Latn'])
    for (const type of ['cardinal', 'ordinal'] as const) {
      const rules = new Intl.PluralRules(locale, { type });
      console.log(locale, type, rules.resolvedOptions().pluralCategories.sort().join(), numbers.map((n) => rules.select(n)).join(' '));
      console.log(rules.selectRange(0, 1), rules.selectRange(1, 2), rules.selectRange(1, 5));
    }
  console.log(new Intl.PluralRules('ja').resolvedOptions().pluralCategories, new Intl.PluralRules('en', { minimumFractionDigits: 1 }).select(1));
  attempt(() => loose<() => void>(Intl.PluralRules)());
  attempt(() => new Intl.PluralRules('en').selectRange(NaN, 2));
  attempt(() => new Intl.PluralRules('en').selectRange(1, loose(undefined)));
  attempt(() => new Intl.PluralRules('en', { type: loose('x') }));
}

export function main(): void {
  mixed();
  parts();
  options();
  values();
  plurals();
}
