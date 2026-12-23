// Writes the locale data that `Intl` needs, from CLDR's JSON, into `numbers.bin` and `names.bin`.
//
//   npm pack cldr-core@48.2.0 cldr-numbers-full@48.2.0 cldr-units-full@48.2.0 \
//     cldr-dates-full@48.2.0 cldr-localenames-full@48.2.0
//   (unpack each into <dir>/<name>-48.2.0)
//   node cldr.mjs <dir>
//
// Run it with Node 22, which has CLDR 48 too: `Intl.supportedValuesOf`'s values, and the time zones
// of regions, are Node's. The data is Unicode's, under the licence in LICENSE.
//
// Each file is an index and one deflated chunk of text for each language.
// A chunk has a section for each locale: a line `@<locale> <parent>`, then `<key>=<value>` for
// what differs from the parent. The fields of a value are separated by U+001F.

import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

const VERSION = '48.2.0';
const FIELD = '\x1f';
const dir = process.argv[2];
const read = (name, file) => JSON.parse(fs.readFileSync(path.join(dir, `${name}-${VERSION}`, file), 'utf8'));
const supplemental = (name) => read('cldr-core', `supplemental/${name}.json`).supplemental;

const parents = supplemental('parentLocales').parentLocales.parentLocale;
const known = new Set(fs.readdirSync(path.join(dir, `cldr-numbers-full-${VERSION}`, 'main')));

/** Names that ICU has for other locales. */
const ALIASES = { ars: 'ar-SA' };

/** The locale that a locale inherits from. */
function parentOf(locale) {
  if (locale === 'und') return '';
  const own = parents[locale];
  if (own) return own === 'root' ? 'und' : own;
  return locale.includes('-') ? locale.slice(0, locale.lastIndexOf('-')) : 'und';
}

/** The locales that Node has: `locales.rs` lists them. */
const available = fs
  .readFileSync(new URL('../src/builtins/intl/locales.rs', import.meta.url), 'utf8')
  .match(/LOCALES: &str = "\\\n([^"]*)"/)[1]
  .split(/[\s\\]+/)
  .filter(Boolean)
  .map((entry) => entry.split(':')[0]);

/** The parent of each locale with data, and of each that Node has under another name. */
const tree = new Map();
function add(locale) {
  if (!locale || tree.has(locale)) return;
  let parent = ALIASES[locale] ?? parentOf(locale);
  if (!known.has(locale)) {
    // `zh-TW` is `zh-Hant-TW`, and `sr-BA` is `sr-Cyrl-BA`.
    const { language, script, region } = new Intl.Locale(locale).maximize();
    const full = `${language}-${script}-${region}`;
    const isShort = !locale.includes(script) && locale.endsWith(`-${region}`);
    if (!ALIASES[locale] && isShort && (known.has(full) || known.has(`${language}-${script}`))) parent = full;
  }
  tree.set(locale, parent);
  add(parent);
}
available.forEach(add);
// What every other language falls back to.
add('und');

/** One pattern for each plural category, without those that are like `other`. */
function plurals(source, prefix) {
  const other = source[`${prefix}other`];
  const fields = [];
  for (const category of ['0', '1', 'zero', 'one', 'two', 'few', 'many']) {
    const text = source[prefix + category];
    if (text !== undefined && text !== other) fields.push(`${category}:${text}`);
  }
  if (other !== undefined) fields.push(`other:${other}`);
  return fields;
}

/** The patterns of compact notation: `<zeros in the smallest number>:<category>:<pattern>`. */
function compact(source, suffix) {
  const magnitudes = [...new Set(Object.keys(source).map((key) => key.split('-')[0]))];
  return magnitudes
    .flatMap((magnitude) => {
      const own = {};
      for (const key in source) {
        const [, category] = new RegExp(`^${magnitude}-count-([a-z0-9]+)$`).exec(key) ?? [];
        if (category) own[category] = source[key + suffix] ?? source[key];
      }
      return plurals(own, '').map((field) => `${magnitude.length - 1}:${field}`);
    })
    .join(FIELD);
}

const spacings = new Map();

const formats = new Map();

/** A currency's own format, with what it leaves out from the locale that first has it. */
function currencyFormat(locale, code, format, data) {
  const parent = tree.get(locale);
  if (known.has(parent) && !formats.has(parent)) numbers(parent);
  if (!formats.has(locale)) formats.set(locale, new Map());
  const text = format.join(FIELD);
  const inherited = formats.get(parent)?.get(code);
  let full = inherited?.full;
  if (inherited?.text !== text) {
    const symbols = data.get('symbols latn').split(FIELD);
    const usual = [data.get('standard latn'), symbols[0], symbols[1]];
    full = format.map((own, index) => own ?? usual[index]).join(FIELD);
  }
  formats.get(locale).set(code, { text, full });
  return full;
}

function numbers(locale) {
  const data = new Map();
  const own = read('cldr-numbers-full', `main/${locale}/numbers.json`).main[locale].numbers;
  data.set('nu', own.defaultNumberingSystem);
  data.set('group', own.minimumGroupingDigits);
  for (const key in own) {
    const [, table, system] = /^(\w+)-numberSystem-(\w+)$/.exec(key) ?? [];
    const value = own[key];
    if (table === 'symbols') {
      const names = ['decimal', 'group', 'percentSign', 'plusSign', 'minusSign', 'approximatelySign'];
      names.push('exponential', 'infinity', 'nan', 'currencyDecimal', 'currencyGroup', 'timeSeparator');
      data.set(`symbols ${system}`, names.map((name) => value[name] ?? '').join(FIELD));
    } else if (table === 'decimalFormats') {
      data.set(`decimal ${system}`, value.standard);
      for (const length of ['long', 'short'])
        data.set(`compact-${length} ${system}`, compact(value[length].decimalFormat, ''));
    } else if (table === 'percentFormats') {
      data.set(`percent ${system}`, value.standard);
    } else if (table === 'scientificFormats') {
      // ICU doesn't use these.
    } else if (table === 'miscPatterns') {
      data.set(`range ${system}`, value.range);
      data.set(`approximately ${system}`, value.approximately);
    } else if (table === 'currencyFormats') {
      for (const name of ['standard', 'accounting']) {
        data.set(`${name} ${system}`, value[name]);
        data.set(`${name}-alpha ${system}`, value[`${name}-alphaNextToNumber`] ?? value[name]);
      }
      const short = value.short?.standard;
      if (short) {
        data.set(`compact-currency ${system}`, compact(short, ''));
        data.set(`compact-currency-alpha ${system}`, compact(short, '-alt-alphaNextToNumber'));
      }
      data.set(`named ${system}`, plurals(value, 'unitPattern-count-').join(FIELD));
      const spacing = JSON.stringify(value.currencySpacing);
      if (!spacings.has(spacing)) spacings.set(spacing, `${locale} ${system}`);
    }
  }
  const { currencies } = read('cldr-numbers-full', `main/${locale}/currencies.json`).main[locale].numbers;
  for (const code in currencies) {
    const own = currencies[code];
    const symbol = own.symbol ?? code;
    const names = { ...own, 'displayName-count-other': own['displayName-count-other'] ?? own.displayName };
    const fields = [symbol === code ? '' : symbol, own['symbol-alt-narrow'] ?? ''];
    fields.push(own.displayName === names['displayName-count-other'] ? '' : (own.displayName ?? ''));
    data.set(`$${code}`, [...fields, ...plurals(names, 'displayName-count-')].join(FIELD));
    const format = [own.pattern, own.decimal, own.group];
    if (format.some(Boolean)) data.set(`!${code}`, currencyFormat(locale, code, format, data));
  }
  return data;
}

const simple = Intl.supportedValuesOf('unit');
// Every unit with a pattern of its own for a pair that ECMA-402 allows.
const isUnit = (name) => simple.includes(name) || name.split('-per-').every((part) => simple.includes(part));

function units(locale) {
  const data = new Map();
  const own = read('cldr-units-full', `main/${locale}/units.json`).main[locale].units;
  for (const style of ['long', 'short', 'narrow']) {
    data.set(`${style} per`, own[style].per.compoundUnitPattern);
    for (const key in own[style]) {
      const name = key.replace(/^[a-z]+-/, '');
      if (!isUnit(name)) continue;
      const value = own[style][key];
      const fields = plurals(value, 'unitPattern-count-');
      if (value.perUnitPattern) fields.push(`per:${value.perUnitPattern}`);
      data.set(`${style} ${name}`, fields.join(FIELD));
    }
  }
  return data;
}

const dateFields = (locale) => read('cldr-dates-full', `main/${locale}/dateFields.json`).main[locale].dates.fields;

/** `Intl.RelativeTimeFormat`'s texts: `<count>:<text>` for the special ones, then the patterns. */
function relativeTimes(locale) {
  const data = new Map();
  const own = dateFields(locale);
  for (const unit of ['second', 'minute', 'hour', 'day', 'week', 'month', 'quarter', 'year']) {
    for (const style of ['long', 'short', 'narrow']) {
      const value = own[style === 'long' ? unit : `${unit}-${style}`];
      const special = [-2, -1, 0, 1, 2].flatMap((count) => {
        const text = value[`relative-type-${count}`];
        return text === undefined ? [] : [`${count}:${text}`];
      });
      if (special.length) data.set(`relative ${unit} ${style}`, special.join(FIELD));
      for (const direction of ['past', 'future']) {
        const patterns = value[`relativeTime-type-${direction}`];
        if (patterns) data.set(`${direction} ${unit} ${style}`, plurals(patterns, 'relativeTimePattern-count-').join(FIELD));
      }
    }
  }
  return data;
}

/** What `Intl.Locale` says about regions. */
function regions(locale) {
  const data = new Map();
  if (locale !== 'und') return data;
  const { minDays, firstDay, weekendStart, weekendEnd } = supplemental('weekData').weekData;
  const days = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];
  const day = (table, region) => days.indexOf(table[region] ?? table['001']) + 1;
  for (const region of new Set([minDays, firstDay, weekendStart, weekendEnd].flatMap(Object.keys))) {
    if (region.includes('-')) continue;
    const weekend = [day(weekendStart, region), day(weekendEnd, region)];
    data.set(`week ${region}`, [day(firstDay, region), ...weekend, minDays[region] ?? minDays['001']].join(FIELD));
  }
  for (const [name, own] of Object.entries(supplemental('timeData').timeData))
    data.set(`hours ${name.replace('_', '-')}`, own._preferred);
  for (const [name, own] of Object.entries(supplemental('calendarPreferenceData').calendarPreferenceData))
    data.set(`calendars ${name}`, own.map((calendar) => CALENDARS[calendar] ?? calendar).join(FIELD));
  for (const key of ['calendar', 'collation', 'currency', 'numberingSystem', 'timeZone', 'unit'])
    data.set(`values ${key}`, Intl.supportedValuesOf(key).join(FIELD));
  const letters = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];
  for (const region of ['001', ...letters.flatMap((a) => letters.map((b) => a + b))]) {
    // The region stays as it is written: `BU` isn't replaced by `MM` here.
    const zones = new Intl.Locale(`und-${region}`).timeZones;
    if (zones?.length) data.set(`zones ${region}`, zones.join(FIELD));
  }
  return data;
}

/** The names of calendars in BCP 47 that CLDR has others for. */
const CALENDARS = { gregorian: 'gregory', 'ethiopic-amete-alem': 'ethioaa' };

const FIELDS = { zone: 'timeZoneName', dayperiod: 'dayPeriod', week: 'weekOfYear' };

/** The names that `Intl.DisplayNames` gives. */
function names(locale) {
  const data = new Map();
  const folder = `cldr-localenames-full-${VERSION}/main/${locale}`;
  const load = (file) => {
    // Many locales name no variants.
    if (!fs.existsSync(path.join(dir, folder, `${file}.json`))) return {};
    return read('cldr-localenames-full', `main/${locale}/${file}.json`).main[locale].localeDisplayNames;
  };
  const add = (kind, own) => {
    for (const [key, value] of Object.entries(own)) {
      const [, code, short] = /^([\w-]+?)(-alt-short)?$/.exec(key);
      if (/-(alt|menu)-/.test(code)) continue;
      // CLDR lists what has no name in a locale by its code.
      if (short || value !== code) data.set(`${kind}${short ? '-short' : ''} ${code}`, value);
    }
  };
  add('language', load('languages').languages ?? {});
  add('script', load('scripts').scripts ?? {});
  add('region', load('territories').territories ?? {});
  add('variant', load('variants').variants ?? {});
  const { localeDisplayPattern, types } = load('localeDisplayNames');
  if (localeDisplayPattern) {
    data.set('pattern', localeDisplayPattern.localePattern);
    data.set('separator', localeDisplayPattern.localeSeparator);
  }
  for (const [name, value] of Object.entries(types?.calendar ?? {}))
    if (name !== 'core' && !name.includes('-alt-')) data.set(`calendar ${CALENDARS[name] ?? name}`, value);
  const fields = dateFields(locale);
  for (const name of ['era', 'year', 'quarter', 'month', 'week', 'weekday', 'day', 'dayperiod', 'hour', 'minute', 'second', 'zone'])
    for (const style of ['long', 'short', 'narrow']) {
      const value = fields[style === 'long' ? name : `${name}-${style}`]?.displayName;
      if (value) data.set(`field-${style} ${FIELDS[name] ?? name}`, value);
    }
  return data;
}

/** The rules of every language's plural categories but `other`, without their samples. */
function pluralRules(locale) {
  const data = new Map();
  if (locale !== 'und') return data;
  for (const [file, type] of [['plurals', 'cardinal'], ['ordinals', 'ordinal']])
    for (const [language, own] of Object.entries(supplemental(file)[`plurals-type-${type}`])) {
      const rules = Object.entries(own).map(([key, rule]) => [key.replace('pluralRule-count-', ''), rule.split('@')[0].trim()]);
      data.set(`${type} ${language}`, rules.filter(([, rule]) => rule).map((rule) => rule.join(':')).join(FIELD));
    }
  return data;
}

/** What doesn't depend on a locale, or only on its language. */
function shared(locale) {
  const data = new Map();
  if (locale === 'und') {
    // Arabic digits have signs of their own in every locale. CLDR's JSON leaves out the root's.
    data.set('symbols arab', ['٫', '٬', '٪\u061c', '\u061c+', '\u061c-', '~', 'اس', '∞', 'NaN', '', '', ':'].join(FIELD));
    const marked = (sign) => `\u200e${sign}\u200e`;
    data.set('symbols arabext', ['٫', '٬', '٪', marked('+'), marked('-'), '~', '×۱۰^', '∞', 'NaN', '', '', '٫'].join(FIELD));
    const { fractions, region } = supplemental('currencyData').currencyData;
    const current = Object.entries(region).flatMap(([name, own]) => {
      const last = own.findLast((entry) => {
        const [dates] = Object.values(entry);
        return !dates._to && dates._tender !== 'false';
      });
      return last ? [`${name}:${Object.keys(last)[0]}`] : [];
    });
    data.set('currencies', current.join(FIELD));
    data.set('digits', Object.entries(fractions).map(([code, own]) => `${code}:${own._digits}`).join(FIELD));
    for (const [name, own] of Object.entries(supplemental('numberingSystems').numberingSystems))
      if (own._type === 'numeric') data.set(`digits ${name}`, own._digits);
  }
  const ranges = supplemental('pluralRanges').plurals?.[locale];
  if (ranges) {
    const fields = Object.entries(ranges).map(([key, value]) => {
      const [, start, end] = /start-(\w+)-end-(\w+)/.exec(key);
      return `${start}:${end}:${value}`;
    });
    data.set('ranges', fields.join(FIELD));
  }
  return data;
}

/** Writes the index and the chunks. */
function pack(file, ...sources) {
  const cache = new Map();
  const load = (locale) => {
    if (!cache.has(locale)) {
      const own = known.has(locale) ? sources.flatMap((source) => [...source(locale)]) : [];
      cache.set(locale, new Map(own));
    }
    return cache.get(locale);
  };
  /** A locale's value, or what it inherits. */
  const find = (locale, key) => {
    for (; locale; locale = tree.get(locale)) if (load(locale).has(key)) return load(locale).get(key);
    return undefined;
  };
  const texts = new Map();
  for (const locale of [...tree.keys()].sort()) {
    const parent = tree.get(locale);
    let text = `@${locale} ${parent}\n`;
    for (const [key, value] of load(locale)) if (find(parent, key) !== value) text += `${key}=${value}\n`;
    const language = locale.split('-')[0];
    texts.set(language, (texts.get(language) ?? '') + text);
  }
  let index = '';
  let total = 0;
  const chunks = [];
  for (const [language, text] of texts) {
    const chunk = zlib.deflateRawSync(text, { level: 9 });
    index += `${language} ${chunk.length}\n`;
    total += Buffer.byteLength(text);
    chunks.push(chunk);
  }
  const contents = Buffer.concat([Buffer.from(`${index}\n`), ...chunks]);
  fs.writeFileSync(new URL(file, import.meta.url), contents);
  console.log(file, `${tree.size} locales, ${total} bytes, ${contents.length} deflated`);
}

pack('numbers.bin', shared, numbers, units, relativeTimes, regions, pluralRules);
pack('names.bin', names);
if (spacings.size > 1) console.log('currency spacings:', spacings);
