// Writes the locale data that `Intl` needs, from CLDR's JSON, into `numbers.bin`, `names.bin`
// and `dates.bin`.
//
//   npm pack cldr-core@48.2.0 cldr-numbers-full@48.2.0 cldr-units-full@48.2.0 \
//     cldr-dates-full@48.2.0 cldr-localenames-full@48.2.0 \
//     cldr-bcp47@48.2.0 cldr-cal-{buddhist,chinese,coptic,dangi,ethiopic,hebrew,indian}-full@48.2.0 \
//     cldr-cal-{islamic,japanese,persian,roc}-full@48.2.0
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
  data.set('native', own.otherNumberingSystems.native);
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
    data.set(`calendars ${name}`, own.map((calendar) => CALENDARS[calendar] ?? calendar).filter(isCalendar).join(FIELD));
  for (const key of ['calendar', 'collation', 'currency', 'numberingSystem', 'timeZone', 'unit']) {
    let values = Intl.supportedValuesOf(key);
    if (key === 'calendar') values = values.filter(isCalendar);
    if (key === 'currency') values = namedCurrencies();
    if (key === 'timeZone') values = [...new Set([...values, ...ETC])].sort();
    data.set(`values ${key}`, values.join(FIELD));
  }
  const letters = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];
  for (const region of ['001', ...letters.flatMap((a) => letters.map((b) => a + b))]) {
    // The region stays as it is written: `BU` isn't replaced by `MM` here.
    const zones = new Intl.Locale(`und-${region}`).timeZones;
    if (zones?.length) data.set(`zones ${region}`, zones.join(FIELD));
  }
  return data;
}

/** The currencies that have a name, which ECMA-402 wants, and not those in use, which Node lists. */
function namedCurrencies() {
  const { currencies } = read('cldr-numbers-full', 'main/en/currencies.json').main.en.numbers;
  return Object.keys(currencies).filter((code) => currencies[code].displayName).sort();
}

/** The names of calendars in BCP 47 that CLDR has others for. */
const CALENDARS = { gregorian: 'gregory', 'ethiopic-amete-alem': 'ethioaa' };

/** Whether ECMA-402 allows a calendar. These depend on where the moon is seen. */
const isCalendar = (name) => name !== 'islamic' && name !== 'islamic-rgsa';

/** The time zones of no place, which Node doesn't list. */
const ETC = ['UTC'];
for (let hours = -14; hours <= 12; hours++) if (hours) ETC.push(`Etc/GMT${hours < 0 ? '' : '+'}${hours}`);

const FIELDS = { zone: 'timeZoneName', dayperiod: 'dayPeriod', week: 'weekOfYear' };

/** A file of names for a locale. Some have few or none. */
function localeNames(locale, file) {
  const name = `main/${locale}/${file}.json`;
  if (!fs.existsSync(path.join(dir, `cldr-localenames-full-${VERSION}`, name))) return {};
  return read('cldr-localenames-full', name).main[locale].localeDisplayNames;
}

/** The names that `Intl.DisplayNames` gives. */
function names(locale) {
  const data = new Map();
  const load = (file) => localeNames(locale, file);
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

/** Each calendar of `Intl.DateTimeFormat`, by its name in CLDR, with the package it is in. */
const CALENDAR_PACKAGES = {
  gregorian: 'cldr-dates-full',
  generic: 'cldr-dates-full',
  buddhist: 'cldr-cal-buddhist-full',
  chinese: 'cldr-cal-chinese-full',
  coptic: 'cldr-cal-coptic-full',
  dangi: 'cldr-cal-dangi-full',
  ethiopic: 'cldr-cal-ethiopic-full',
  'ethiopic-amete-alem': 'cldr-cal-ethiopic-full',
  hebrew: 'cldr-cal-hebrew-full',
  indian: 'cldr-cal-indian-full',
  islamic: 'cldr-cal-islamic-full',
  japanese: 'cldr-cal-japanese-full',
  persian: 'cldr-cal-persian-full',
  roc: 'cldr-cal-roc-full',
};

const LENGTHS = ['full', 'long', 'medium', 'short'];
const APPENDED = ['Era', 'Year', 'Quarter', 'Month', 'Week', 'Week', 'Day-Of-Week', 'Day', 'Day', 'Day', '', 'Hour', 'Minute', 'Second', '', 'Timezone'];
const APPENDED_NAMES = ['era', 'year', 'quarter', 'month', 'week', 'weekOfMonth', 'weekday', 'dayOfYear', 'weekdayOfMonth', 'day', 'dayperiod', 'hour', 'minute', 'second', 'fraction', 'zone'];
const PERIODS = ['am', 'pm', 'midnight', 'noon', 'morning1', 'morning2', 'afternoon1', 'afternoon2', 'evening1', 'evening2', 'night1', 'night2'];

/** How a locale puts dates and times of a calendar together. CLDR's JSON doesn't tell what a locale
 * only inherits, and ICU then takes the Gregorian calendar's pattern or not, so asks Node. */
function findGlue(locale, calendar, candidates) {
  const text = (options) => {
    const format = new Intl.DateTimeFormat(locale, { calendar, timeZone: 'UTC', minute: 'numeric', ...options });
    const parts = format.formatToParts(0);
    const at = parts.findIndex(({ type }) => type === 'minute');
    return at === 0 ? `0${parts[1]?.value}` : `1${parts[at - 1].value}`;
  };
  const found = [text({ month: 'long' }), text({ weekday: 'short' })];
  const between = (pattern) => pattern.replaceAll("'", '').replace(/^.*?\{([01])\}(.*)\{[01]\}.*$/, '$1$2');
  const isIt = (own) => [1, 3].every((length, index) => between(own.split(FIELD)[length]) === found[index]);
  return candidates.find(isIt) ?? candidates[0];
}

/** What `Intl.DateTimeFormat` needs of a calendar. */
function calendar(own) {
  const data = new Map();
  for (const context of ['format', 'stand-alone'])
    for (const width of ['wide', 'abbreviated', 'narrow']) {
      const months = own.months[context][width];
      data.set(`month ${width} ${context}`, Object.values(months).join(FIELD));
      const leap = own.monthPatterns?.[context][width].leap;
      if (leap) data.set(`leap ${width} ${context}`, leap);
    }
  if (own.monthPatterns) data.set('leap numeric', own.monthPatterns.numeric.all.leap);
  if (own.cyclicNameSets) data.set('years', Object.values(own.cyclicNameSets.years.format.abbreviated).join(FIELD));
  for (const [width, key] of [['wide', 'eraNames'], ['abbreviated', 'eraAbbr'], ['narrow', 'eraNarrow']]) {
    const eras = Object.entries(own.eras?.[key] ?? {}).filter(([era]) => !era.includes('-'));
    if (eras.length) data.set(`era ${width}`, eras.map(([, text]) => text).join(FIELD));
  }
  const text = (value) => value._value ?? value;
  data.set('date', LENGTHS.map((length) => text(own.dateFormats[length])).join(FIELD));
  const systems = LENGTHS.map((length) => own.dateFormats[length]._numbers ?? '');
  if (systems.some(Boolean)) data.set('systems', systems.join(FIELD));
  data.set('time', LENGTHS.map((length) => text(own.timeFormats[length])).join(FIELD));
  data.set('at', LENGTHS.map((length) => text(own['dateTimeFormats-atTime'].standard[length])).join(FIELD));
  data.set('glue', LENGTHS.map((length) => text(own.dateTimeFormats[length])).join(FIELD));
  // No option asks for quarters or weeks.
  const available = Object.entries(own.dateTimeFormats.availableFormats).filter(([key]) => !/[QwW-]/.test(key));
  const compare = ([a], [b]) => (a < b ? -1 : 1);
  data.set('available', available.sort(compare).map(([key, value]) => `${key}:${text(value)}`).join(FIELD));
  const { appendItems, intervalFormats } = own.dateTimeFormats;
  data.set('interval', intervalFormats.intervalFormatFallback);
  const intervals = Object.entries(intervalFormats).filter(([, value]) => typeof value !== 'string');
  data.set('intervals', intervals.sort(compare).flatMap(([key, value]) =>
    Object.entries(value).map(([field, pattern]) => `${key}/${field}:${pattern}`)).join(FIELD));
  data.set('append', APPENDED.map((key) => appendItems[key] ?? '{0} ├{2}: {1}┤').join(FIELD));
  return data;
}

const ROOT_GLUE = Array(4).fill('{1} {0}').join(FIELD);
const loadCalendar = (locale, name) =>
  read(CALENDAR_PACKAGES[name], `main/${locale}/ca-${name}.json`).main[locale].dates.calendars[name];
const timesOf = (locale, name) =>
  LENGTHS.map((length) => loadCalendar(locale, name).timeFormats[length]).map((value) => value._value ?? value).join(FIELD);

const knownTimes = new Map();

/** The patterns for times in another calendar than the Gregorian one. CLDR's JSON has those of the
 * Gregorian calendar where a locale has none, but ICU first looks in what the locale inherits. */
function otherTimes(locale, name) {
  const key = `${locale} ${name}`;
  if (!knownTimes.has(key)) knownTimes.set(key, findTimes(locale, name));
  return knownTimes.get(key);
}

function findTimes(locale, name) {
  const own = timesOf(locale, name);
  const parent = tree.get(locale);
  if (locale === 'und' || own !== timesOf(locale, 'gregorian')) return own;
  const options = [{ timeStyle: 'full' }, { timeStyle: 'medium' }];
  // These also differ if the calendar has other patterns for the other hour cycle.
  if (parent !== 'und') options.push(...['h12', 'h23'].map((hourCycle) => ({ timeStyle: 'medium', hourCycle })));
  const format = (calendar) =>
    options.map((own) => new Intl.DateTimeFormat(locale, { calendar, timeZone: 'UTC', ...own }).format(3723000));
  if (`${format(CALENDARS[name] ?? name)}` === `${format('gregory')}`) return own;
  if (!known.has(parent)) return parent ? otherTimes(tree.get(parent), name) : own;
  return parent === 'und' ? timesOf('und', 'gregorian') : otherTimes(parent, name);
}

/** `Intl.DateTimeFormat`'s patterns and names. */
function dates(locale) {
  const data = new Map();
  const load = (name) => loadCalendar(locale, name);
  const calendars = new Map();
  for (const name in CALENDAR_PACKAGES) {
    const own = calendar(load(name));
    if (name !== 'gregorian' && name !== 'generic') {
      own.set('time', otherTimes(locale, name));
      const { at } = Object.fromEntries(calendars.get('gregorian'));
      own.set('at', findGlue(locale, CALENDARS[name] ?? name, [at, own.get('at'), own.get('glue'), ROOT_GLUE]));
    }
    if (name === 'gregorian') own.set('glue', own.get('glue').split(FIELD)[2]);
    else own.delete('glue');
    calendars.set(name, own);
    for (const [key, value] of own) {
      // Most of a calendar's data is that of another one.
      const same = ['gregorian', 'generic'].find((other) => other !== name && calendars.get(other)?.get(key) === value);
      data.set(`${CALENDARS[name] ?? name} ${key}`, same ? `<${CALENDARS[same] ?? same}` : value);
    }
  }
  // It has only the root's patterns.
  if (locale === 'und')
    // ICU's own differ from CLDR's in the space before `a`.
    for (const key of ['time', 'available']) data.set(`iso8601 ${key}`, calendars.get('gregorian').get(key).replaceAll(' a', '\u202fa'));
  data.set('iso8601 at', findGlue(locale, 'iso8601', [calendars.get('gregorian').get('at'), ROOT_GLUE]));
  const { days, dayPeriods } = load('gregorian');
  for (const context of ['format', 'stand-alone'])
    for (const [width, names] of Object.entries(days[context]))
      data.set(`days ${width} ${context}`, Object.values(names).join(FIELD));
  for (const [width, names] of Object.entries(dayPeriods.format))
    data.set(`periods ${width}`, PERIODS.map((name) => names[name] ?? '').join(FIELD));
  const fields = dateFields(locale);
  data.set('fields', APPENDED_NAMES.map((name) => fields[name]?.displayName ?? (name === 'fraction' ? 'F14' : '')).join(FIELD));
  return data;
}

const zoneTypes = supplemental('metaZones').metaZones;
const zoneRegions = new Map();
for (const [key, value] of regions('und')) {
  const [, region] = /^zones ([A-Z]{2})$/.exec(key) ?? [];
  // Not for a region such as `UK`, which is replaced by another one.
  if (region && new Intl.Locale(`und-${region}`).region === region) for (const zone of value.split(FIELD)) zoneRegions.set(zone, region);
}

/** The leaves of the tree of time zones, by name. */
function flatten(tree, prefix = '') {
  return Object.entries(tree).flatMap(([key, value]) => {
    const isLeaf = Array.isArray(value) || '_type' in value;
    return isLeaf ? [[prefix + key, value]] : flatten(value, `${prefix}${key}/`);
  });
}

/** The names of time zones. */
function timeZones(locale) {
  const data = new Map();
  const own = read('cldr-dates-full', `main/${locale}/timeZoneNames.json`).main[locale].dates.timeZoneNames;
  const formats = ['hourFormat', 'gmtFormat', 'regionFormat', 'fallbackFormat'];
  data.set('gmt', formats.map((name) => own[name]).join(FIELD));
  const names = (value) =>
    ['long', 'short'].flatMap((length) => ['generic', 'standard', 'daylight'].map((kind) => value[length]?.[kind] ?? ''));
  for (const [name, value] of Object.entries(own.metazone ?? {})) data.set(`meta ${name}`, names(value).join(FIELD));
  for (const [name, value] of flatten(own.zone)) {
    if (value.exemplarCity) data.set(`city ${name}`, value.exemplarCity);
    if (names(value).some(Boolean)) data.set(`zone ${name}`, names(value).join(FIELD));
  }
  const { territories = {} } = localeNames(locale, 'territories');
  for (const region of new Set(zoneRegions.values()))
    if (territories[region] && territories[region] !== region) data.set(`region ${region}`, territories[region]);
  return data;
}

/** What `Intl.DateTimeFormat` needs that doesn't depend on a locale. */
function sharedDates(locale) {
  const data = new Map();
  if (locale !== 'und') return data;
  const { tz } = read('cldr-bcp47', 'bcp47/timezone.json').keyword.u;
  const names = Object.values(tz).flatMap((own) => own._alias?.split(' ') ?? []);
  const aliases = names.flatMap((name) => {
    try {
      return `${name}:${new Intl.DateTimeFormat('en', { timeZone: name }).resolvedOptions().timeZone}`;
    } catch {
      return [];
    }
  });
  data.set('aliases', aliases.join(FIELD));
  for (const [zone, own] of flatten(zoneTypes.metazoneInfo.timezone)) {
    // Newer than this release of CLDR: Morocco goes back to Greenwich's time.
    if (own.at(-1).usesMetazone._to === '2018-10-28 02:00')
      own.push({ usesMetazone: { _mzone: 'Europe_Western', _from: '2026-09-20 01:00' } });
    const spans = own.map(({ usesMetazone: { _mzone, _from, _to } }) => {
      // ICU's limits where there is none.
      const minutes = (time) => Date.parse(`${time.replace(' ', 'T')}Z`) / 60000;
      return `${minutes(_from ?? '1970-01-01 00:00')}:${minutes(_to ?? '9999-12-31 23:59')}:${_mzone}`;
    });
    data.set(`uses ${zone}`, spans.join(FIELD));
  }
  for (const { mapZone: { _other, _type, _territory } } of zoneTypes.metazones)
    data.set(`golden ${_other}${_territory === '001' ? '' : ` ${_territory}`}`, _type);
  const primary = Object.values(supplemental('primaryZones').primaryZones);
  for (const [zone, region] of zoneRegions) {
    const others = [...zoneRegions].filter(([, own]) => own === region).length > 1;
    data.set(`place ${zone}`, others && !primary.includes(zone) ? `${region}:` : region);
  }
  const eras = Object.values(supplemental('calendarData').calendarData.japanese.eras);
  data.set('japanese starts', eras.map((era) => era._start).join(FIELD));
  for (const [language, rules] of Object.entries(supplemental('dayPeriods').dayPeriodRuleSet)) {
    const spans = Object.entries(rules).map(([name, own]) => {
      const hour = (time) => Number.parseInt(time, 10);
      return own._at ? `${name}:${hour(own._at)}` : `${name}:${hour(own._from)}:${hour(own._before)}`;
    });
    data.set(`hours ${language}`, spans.join(FIELD));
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
pack('dates.bin', sharedDates, dates, timeZones);
if (spacings.size > 1) console.log('currency spacings:', spacings);
