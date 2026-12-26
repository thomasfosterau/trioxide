// Regular expressions whose patterns the compiler turns into Rust, matched in texts of one byte for
// each code unit and others. Half of the patterns were made at random.

const TEXTS = [
  '', 'a', 'ab', 'abc', 'aabbaab', 'ba-ab c', 'aaaaab', 'abcabcab', 'bcbca\naab', '-b1 Aab', 'acbd abcdd', 'zaacbbbcac',
  'ada.l+x@example.com', '2026-12-26 2027-01', '#a1B2c3', '#abcd', 'DELETE', 'let x = 1; const y = xlet', 'a in b instanceof c i',
  'app.config.tsx', '  hello  world ', 'say "a \\" b" and \'it\\\'s\' ""', 'x /* one */ y /* two\n */ z', '<div class="a">b</div><br/>',
  '1,234,567.89e-3 12 1234', '192.168.0.1', '256.1.1.1', 'the the cat cat', '${a} and ${b}', 'someHTMLElement2Dom', 'one\r\n12px\n',
  'caf\u00e9 \u00c9\u00dc \u00df\u00ff\u00b5', '\u2028ab', 'ab\u0101ab \u0103', 'the \u0436 let a.ts',
];

let hash = 0;

function add(text: string): void {
  for (let index = 0; index < text.length; index++) hash = (Math.imul(hash, 31) + text.charCodeAt(index)) | 0;
}

function shown(found: RegExpExecArray): string {
  return found.index + JSON.stringify(found) + JSON.stringify(found.groups);
}

function show(regexp: RegExp): void {
  hash = 0;
  let count = 0;
  for (const text of TEXTS) {
    regexp.lastIndex = 0;
    for (let round = 0; round < 30; round++) {
      const found = regexp.exec(text);
      if (found === null) break;
      count++;
      add(shown(found));
      if (!regexp.global && !regexp.sticky) break;
      if (found[0] === '') regexp.lastIndex++;
    }
    regexp.lastIndex = 1;
    add(String(regexp.test(text)) + regexp.lastIndex);
    regexp.lastIndex = 0;
    add(text.replace(regexp, '<$1>') + text.replace(regexp, '') + text.split(regexp).join('|'));
  }
  console.log(regexp.source, regexp.flags, count, hash);
}

function direct(text: string): void {
  console.log(
    /^([a-z.+]+)@([a-z.]+)$/.exec(text)?.[2],
    text.match(/[a-c]+/g)?.join('|'),
    text.split(/\s*(,|-)\s*/).join('|'),
    text.replace(/^\s+|\s+$/g, '').length,
    text.replace(/\.(?:ts|tsx)$/, ''),
    text.replace(/(a)|(b)/g, '[$2$1]'),
    text.replace(/b+/g, (found) => found.length + '!'),
    /(?:x|y)?z|d$/.test(text),
    [...text.matchAll(/(\w)(\d)?/g)].length,
  );
}

/** Patterns that are only matched with one kind of text, or written out differently at run time. */
function rare(): void {
  const longest = /(?<digit>\d)(?:(-)(x)?){600}/.exec('a1' + '-'.repeat(600));
  console.log(longest?.length, longest?.[1], longest?.[2], longest?.[3], longest?.groups?.digit);
  console.log(/[^\u0430-\u0432]+/i.exec('\u0410\u0431vw\u0412')?.[0], /[^\u00e0-\u0148]/gi[Symbol.replace]('a\u00c9\u0147b', '.'));
  console.log(/(?<first>\u0436)(?<second>.)?/iu.exec('a\u0416')?.groups, /(\u01c4)\1/i.test('\u01c5\u01c6'));
}

const special = /[&<]/g;

function escaped(text: string): string {
  special.lastIndex = 0;
  let out = '';
  let last = 0;
  while (special.test(text)) {
    const at = special.lastIndex - 1;
    out += text.substring(last, at) + (text[at] === '&' ? '&amp;' : '&lt;');
    last = at + 1;
  }
  return out + text.substring(last);
}

/** What `test` does with `lastIndex`. */
function indexes(): void {
  console.log(escaped('nothing'), escaped(''), escaped('a<b && c'), escaped('\u0436<\u0436'), special.lastIndex);
  for (const index of [1.5, -0, -3, NaN, 4, 5, 2 ** 32]) {
    special.lastIndex = index;
    console.log(index, special.test('a<&b'), special.lastIndex);
  }
  const sticky = /b/y;
  sticky.lastIndex = 1;
  console.log(sticky.test('abb'), sticky.lastIndex, sticky.test('abb'), sticky.test('abb'), sticky.lastIndex);
  const frozen = Object.freeze(/a/g);
  for (const change of [() => frozen.test('a'), () => (frozen.lastIndex = 0)]) {
    try {
      console.log(change());
    } catch (error) {
      console.log(String(error));
    }
  }
}

export function main(): void {
  for (const text of TEXTS) direct(text);
  rare();
  indexes();
  show(/^([a-z0-9_.+-]+)@([a-z0-9-]+)\.([a-z]{2,})$/i);
  show(/^\d{4}-(\d{2})-(\d{2})$/);
  show(/^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i);
  show(/^(?:get|post|put|delete)$/i);
  show(/\b(?:const|let|var)\b/g);
  show(/\b(?:in|instanceof|i)\b/g);
  show(/\.(?:js|ts|jsx|tsx|com)$/);
  show(/^\s+|\s+$/g);
  show(/"(?:[^"\\]|\\.)*"/g);
  show(/'((?:\\'|[^'])*)'/g);
  show(/\/\*[^]*?\*\//g);
  show(/<(\/)?([a-z][\w-]*)([^>]*?)(\/)?>/gi);
  show(/(\d+)(?:\.(\d+))?(?:e([+-]?\d+))?/gi);
  show(/\d{1,3}(?:,\d{3})*(?!\d)/g);
  show(/^(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?!$)|$)){4}$/);
  show(/(\w+)\s+\1\b/g);
  show(/(?<year>\d{4})-(?<month>\d\d)/g);
  show(/\$\{([^}]+)\}/g);
  show(/([A-Z])([A-Z][a-z])|([a-z\d])([A-Z])/g);
  show(/[\s,]+/g);
  show(/(?=.*\d)(?=.*[a-z]).{4,}/);
  show(/^(-?\d+)(\w*)$/m);
  show(/^.*$/gm);
  show(/a|ab|abc/y);
  show(/(a+)+b/);
  show(/(?:a|ab)(?:c|bcd)(d*)/g);
  show(/[^\0-\x7f]/g);
  show(/[é-ü]+|[À-Ý]/gi);
  show(/ß|ÿ|µ/gi);
  show(/(?:)/g);
  show(/()|x/g);
  show(/(a*)*/g);
  show(/(a|b)*?c/g);
  show(/(?:(a)|(b)|c)+/g);
  show(/(z)((a+)?(b+)?(c))*/g);
  show(/(?!(a)b)\1a/);
  show(/(?=(a+))\1b?/g);
  show(/a{0}b/g);
  show(/(?:ab){2,3}?c?/g);
  show(/[]|a/g);
  show(/[^]b/gs);
  show(/.b/gs);
  show(/.b/g);
  show(/\Ba\B/g);
  show(/[\w.]+@/g);
  show(/ab?c?d?/g);
  show(/\u0101|b/g);
  show(/[a\u0101-\u0105]+/g);
  show(/c??-{1,3}/gu);
  show(/(?:ab)*?c+/g);
  show(/ab(?:$)/gu);
  show(/b(?=(c(?:a*)cab|(b)+?(c)*?(\3-a\d)($(?:aa)*.\B))|\s??-)/g);
  show(/(?:ab)+?(b{2}(?:(?:c?)))a(?:ba)?/gi);
  show(/[a-c]{1,2}c{2}/gm);
  show(/((?:b\B$)*?c+?)-b{0,3}?/gs);
  show(/(?:-?(?:ab)+aab)/g);
  show(/a*?(?!(a|(?:abc)?)??)(?=(?!c)(?:(?:ab[é-ü]*?)?)??b)/g);
  show(/(?:ab){0}(?:[^a]?)\d/gu);
  show(/a{2,}|abc-/gs);
  show(/(b?|(?:(?:a??)[]))c/gu);
  show(/[^]b((a(?:c{2,}).*)^|\1(-{1,3}\wbac)){0,3}?\w/gs);
  show(/(?:(a*?)^)/gy);
  show(/-{2,}\W/);
  show(/(b\1(?:b)*?)/g);
  show(/[^a]{1,3}(?:ab)*/g);
  show(/(a(?=(\2b??\1??-){1,2}(?:c{0}\2*))é){1,2}/gm);
  show(/\b$((c)(?:bb*?a))*|cc{0,3}?$[]|-*/gs);
  show(/(?=A)/gm);
  show(/(?=a??aa(a?)*?b)ba/gi);
  show(/|b{1,2}/gu);
  show(/(?:ab)*/gm);
  show(/[ab]|c{2}(?:(?!(?:b{1,3}))^a?a+)(?:ba){1,2}/gi);
  show(/a+?|b*?(a(\d(?:ba*?-|bb|b)){0,3}?-)??c{0}a/g);
  show(/ab\W{0}|a|baba(?:ba)??/g);
  show(/c((($\3{2}[^a]-?)b|b)){2,}(?:([é-ü]|-(\2b){0}){0,3}?)/);
  show(/aaaab/gy);
  show(/(?:-{1,2}(?=b{0}\w{2})((b[ab]*?\s?\2|\s{1,3}c))+|()a)/gu);
  show(/c{1,3}/g);
  show(/a*?b{1,2}/gy);
  show(/a{2,}(?:){0,3}?(?:(aa(?:[^]))(b+c*?))/);
  show(/$-|(?:aa){0}/gu);
  show(/[]-abc/g);
  show(/a{0,3}?/);
  show(/(((\d{0}^bc*?)(\w[é-ü]+)+\W(aa{0}){1,2})*)/gy);
  show(/(a{1,2}|^|c??\1{1,3})+?-/gy);
  show(/(?!abb)[^b-]abc[]/);
  show(/c{0}a|ba/gs);
  show(/\d{2,}-{1,3}A/gm);
  show(/((b(?!ccc)aa-){2}$\B)/g);
  show(/(?:aa)??|(b.)*/g);
  show(/c(?!([é-ü]*(\Bab?)){2}|[]|b)/gi);
  show(/-baabb/g);
  show(/ababb/gs);
  show(/c{0,3}?/g);
  show(/((bc\1)*?){0,3}?/gs);
  show(/\W{1,3}\B/gu);
  show(/b+c*|($\d{1,2})ab{0,3}?-+?/g);
  show(/(?=[é-ü]-)c|(?:\W{0}(a+))?|(?:(?:ab{0}(?:)+-)\W*)\1/g);
  show(/aba*(?:ba){1,3}/g);
  show(/\ba((?=\1(?:[é-ü]?|$\b|\1b+?bc?))a*?[ab]?)c{2}/gm);
  show(/-*?-{0}c/g);
  show(/(?!((?:$){0,3}?)+?b)/gm);
  show(/a{1,3}c{2}(?:aa){0}/gy);
  show(/b??éaba/g);
  show(/(?:(c(?:\1b{0,3}?c-))(a?))/g);
  show(/(?:(?:a+?|c*?(?:)(bb+)|-{0}[a-c](?:-^\w{1,3}))b|c?)b/gy);
  show(/(?=(?!(\W^-A))(c+.(?:aa)*){2})$a[]/g);
  show(/(?=c{1,3}|ab|c{1,3})^(?:c??)/gs);
  show(/|c{1,2}[a-c](?![]?)/);
  show(/(\bcA|\b|(?:[^]{0}(?!aa))-*?(){0,3}?(?:[]??(?:-+\b)$))/gs);
  show(/(-)\1\1*(?=(?:(?:Ab\1{2})+(?:a)+))/gu);
  show(/[^b-]|(?:a)[é-ü]/);
  show(/(?:[])(){2}ab\1/gi);
  show(/(?:a{0})abc/gs);
  show(/(?:abc(?:.(?:aA?||-{2}^)aa(?=abcb??aa|\BabcA|ab))?)a/g);
  show(/aa-|(?:é{0,3}?)[^]/gi);
  show(/((\1(a)-{1,2})){0,3}?---/gu);
  show(/aab?|[^]{0}|\s{2}\Wba([]c*){2}/);
  show(/c*(?:-?c*)/gm);
  show(/(?:(?:(?!abcabca)(?:ab){0,3}?a))/gu);
  show(/[^]b+aba*?/gy);
  show(/(?:abc-^)c??b/gu);
  show(/\s+ab/gy);
  show(/((a){2}a{1,3}\2)/gi);
  show(/[^]{0,3}?a{1,3}-/gi);
  show(/b((?:ba(?=\Wc{2,}[^b-]{0,3}?\1)(?:^\1[]*?)*))\W^/gi);
  show(/-*?c-*?abc/gi);
  show(/(-){1,2}/gy);
  show(/\B(?:abc()|\B|a+aa)a/);
  show(/c[ab]??b*?a{0,3}?/gm);
  show(/(?:c(ab)*?)[é-ü]+((?:\B))-/gs);
  show(/a??(\1{1,3}(?:abc)??\B-).{2}/gy);
  show(/a[a-c][^]|(?:(c{1,2})-é\1)[^a]*/gi);
  show(/c(?:ba){0}/gy);
  show(/ab(?:\b\d{1,2}a{0})cb/gs);
  show(/(?=a)/gm);
  show(/ab(?:(c)a\W){0}/gs);
  show(/(?:(?:A((?:ba){2,}|))?cc{1,2})/g);
  show(/(?=()((?:ab|[^b-]){1,3}))/gi);
  show(/-(?:(?:ab)*?){1,2}||(?:aa){2,}/);
  show(/(?:\b)/gu);
  show(/$a(c+\1){1,3}a/);
  show(/b*?c{2,}\w/gu);
  show(/[^]{2}(?:ab){1,2}b/gm);
  show(/(?:abc){1,2}(?:ab??c){1,2}(?:ab){1,2}/g);
  show(/ab|(ba(?:aa)*\bc*?)|b{2}/);
  show(/|((?:[]{1,2}){1,2}\1ab|a{1,3}bb){2,}((?:a+?a)c)/g);
  show(/(?:ab)??\B/gs);
  show(/-(((?:bcb)|[]+?-))\wé{1,3}/gi);
  show(/(?:aa{1,3}ab)cc/g);
  show(/ab|a|b{0}c+?b/g);
  show(/cb|(?:(?=(?:ab)*)a-){1,2}b|a^abc/gy);
  show(/c(?=[ab]{1,3}\w)/);
  show(/^$|a|ba/gs);
  show(/(?:\B(?=(?:aa)??(?:(?:ab)??)\Ba)$)/gu);
  show(/((.?\2(?!-*a(?:ab)*|c-{2,}-))*(|a+?()c|a(\2)-))/gi);
  show(/c[^a]b/g);
  show(/b{0,3}?b|[a-c]{2,}|$/);
}
