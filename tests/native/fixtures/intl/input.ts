// Intl.Collator, Intl.ListFormat, Intl.Segmenter and the methods that take a locale.
function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(`${(error as Error).name}: ${(error as Error).message}`);
  }
}

const loose = <T>(value: unknown): T => value as T;
const words = ['zebra', 'Äpfel', 'apfel', 'Apfel', 'école', 'eclair', 'ñandu', 'nube', 'ö', 'z', 'o', 'æ', 'aa', 'å', 'ch', 'cz', '10', '9', '_a', '-b', ' c', 'ß', 'ss', 'i', 'ı', 'I'];

function locales(): void {
  console.log(Intl, typeof Intl, Object.prototype.toString.call(Intl));
  attempt(() => Intl.getCanonicalLocales(['EN-us', 'zh-hant-tw', 'sh', 'de-DE-u-co-phonebk', 'en-US']));
  attempt(() => Intl.getCanonicalLocales('iw'));
  attempt(() => Intl.getCanonicalLocales());
  attempt(() => Intl.getCanonicalLocales('x'));
  attempt(() => Intl.getCanonicalLocales('en_US'));
  attempt(() => Intl.getCanonicalLocales(loose([1])));
  attempt(() => Intl.getCanonicalLocales(loose(null)));
  for (const locale of ['de-XX', 'zh-TW', 'zh-Hant-HK', 'sr-Latn-RS', 'pt-PT', 'nb-NO', 'en-GB-oxendict', 'de-CH-1996'])
    console.log(
      locale,
      new Intl.Collator(locale).resolvedOptions().locale,
      new Intl.ListFormat(locale).resolvedOptions().locale,
      new Intl.Segmenter(locale).resolvedOptions().locale,
    );
}

function collation(): void {
  for (const locale of ['en', 'de', 'de-u-co-phonebk', 'sv', 'da', 'es', 'es-u-co-trad', 'cs', 'tr', 'fr-CA', 'lt', 'et', 'sk'])
    console.log(locale, [...words].sort(new Intl.Collator(locale).compare).join(' '));
  console.log(['東', '北', '京', '上'].sort(new Intl.Collator('zh').compare).join(''));
  console.log(['東', '北', '京', '上'].sort(new Intl.Collator('zh-Hant').compare).join(''));
  console.log(['東', '北', '京', 'あ', 'ア', 'い'].sort(new Intl.Collator('ja').compare).join(''));
  for (const sensitivity of ['base', 'accent', 'case', 'variant'] as const) {
    const { compare } = new Intl.Collator('en', { sensitivity });
    console.log(sensitivity, compare('a', 'á'), compare('a', 'A'), compare('a', 'a'), compare('a', 'b'));
  }
  console.log(['a10', 'a9', 'a1'].sort(new Intl.Collator('en', { numeric: true }).compare));
  console.log(['b', 'B', 'a', 'A'].sort(new Intl.Collator('en', { caseFirst: 'upper' }).compare));
  console.log(new Intl.Collator('en', { ignorePunctuation: true }).compare('a-b', 'ab'), new Intl.Collator('en').compare('a-b', 'ab'));
  console.log(new Intl.Collator('de-u-co-phonebk-kn-true-kf-upper').resolvedOptions());
  console.log(new Intl.Collator('de-u-kn', { usage: 'search', sensitivity: 'base', numeric: false, caseFirst: 'lower' }).resolvedOptions());
  console.log(new Intl.Collator('zh-u-co-search').resolvedOptions(), new Intl.Collator('th').resolvedOptions().ignorePunctuation);
  const collator = Intl.Collator('en');
  console.log(collator, collator.compare === collator.compare, collator.compare.name, collator.compare.length);
  console.log(['b', 'á', 'a', 'Z', 'ä', 'A', '_', '1'].sort((x, y) => x.localeCompare(y)));
  console.log('a'.localeCompare('A', 'en', { sensitivity: 'base' }), 'ä'.localeCompare('z', 'sv'), 'ä'.localeCompare('z', ['de', 'sv']));
  console.log('résumé'.localeCompare('resume'), 'a'.localeCompare('b'), 'b'.localeCompare('a'), 'a'.localeCompare('a'), '\ud800'.localeCompare('a'));
  attempt(() => new Intl.Collator('de', { usage: loose('q') }));
  attempt(() => new Intl.Collator('de', loose(null)));
  attempt(() => Intl.Collator.prototype.resolvedOptions.call(loose({})));
  attempt(() => Intl.Collator.supportedLocalesOf(['de', 'xx', 'en-GB-u-co-phonebk']));
}

function lists(): void {
  for (const locale of ['en', 'en-GB', 'de', 'es', 'he', 'ja', 'fr', 'pt', 'zh', 'ar'])
    for (const type of ['conjunction', 'disjunction', 'unit'] as const) {
      const text = (['long', 'short', 'narrow'] as const).map((style) => {
        const format = new Intl.ListFormat(locale, { type, style });
        return [['a'], ['a', 'b'], ['a', 'b', 'c'], ['a', 'b', 'c', 'd']].map((list) => format.format(list)).join(' | ');
      });
      console.log(locale, type, text.join(' || '));
    }
  const spanish = new Intl.ListFormat('es');
  console.log(spanish.format(['Juan', 'Isabel']), spanish.format(['agua', 'hielo']), new Intl.ListFormat('es', { type: 'disjunction' }).format(['siete', 'ocho']));
  const format = new Intl.ListFormat('de');
  console.log(format, format.resolvedOptions(), format.formatToParts(['x', '', 'z']), format.formatToParts([]));
  console.log(format.format('abc'), format.format(new Set(['\ud800', 'b'])).charCodeAt(0));
  attempt(() => format.format(loose([1])));
  attempt(() => new Intl.ListFormat('de', { type: loose('q') }));
  attempt(() => new Intl.ListFormat('de', loose(1)));
  attempt(() => loose<() => void>(Intl.ListFormat)());
}

function segments(): void {
  const word = new Intl.Segmenter('en', { granularity: 'word' });
  const parts = word.segment('Hi there, 3.5 世界!');
  console.log(parts, [...parts], parts.containing(4), parts.containing(99), parts.containing(-1), parts.containing());
  console.log(parts[Symbol.iterator](), parts[Symbol.iterator]().next(), Object.prototype.toString.call(parts));
  console.log([...new Intl.Segmenter().segment('e\u0301👩‍👩‍👧🇦🇺🇳🇿\r\nक्षि')].map(({ segment, index }) => [segment, index]));
  console.log([...new Intl.Segmenter('en', { granularity: 'sentence' }).segment('Hi. How are you? Ok, 3.5 it is! "Yes." Bye')].map(({ segment }) => segment));
  console.log([...new Intl.Segmenter('th', { granularity: 'word' }).segment('สวัสดีครับ')].map(({ segment }) => segment));
  console.log([...new Intl.Segmenter('ja', { granularity: 'word' }).segment('吾輩は猫である。')].map(({ segment }) => segment));
  console.log([...word.segment('')], [...word.segment(loose(12))].length, word, word.resolvedOptions());
  attempt(() => new Intl.Segmenter('en', { granularity: loose('q') }));
}

export function main(): void {
  locales();
  collation();
  lists();
  segments();
  console.log('i'.toLocaleUpperCase('tr'), 'I'.toLocaleLowerCase('tr'), 'I'.toLocaleLowerCase(['az', 'en']), 'i'.toLocaleUpperCase('en'));
  console.log('Άγιος'.toLocaleUpperCase('el'), 'Ì'.toLocaleLowerCase('lt').length, 'ß'.toLocaleUpperCase(), 'ΑΣ'.toLocaleLowerCase());
  attempt(() => 'i'.toLocaleUpperCase('x'));
}
