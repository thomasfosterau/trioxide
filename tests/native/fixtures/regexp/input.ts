// RegExp: syntax, flags, every method that takes one, named groups, lookbehind, `lastIndex`.

const show = (m: RegExpMatchArray | null) => m && [...m, m.index, m.groups && { ...m.groups }];

export function main() {
  console.log(show(/(\d+)-(?<word>\w+)?/.exec("x 12-ab 34-")), show(/b/.exec("abc")), /z/.exec("abc"));
  console.log("2024-01-15".replace(/(?<y>\d+)-(?<m>\d+)-(?<d>\d+)/, "$<d>/$<m>/$<y> $1 $& $` $' $$ $9"));
  console.log("a-b-c".replace(/-/g, "+"), "a-b-c".replace(/-/, "+"), "abc".replace(/(b)/, (m, g, i, s) => `[${m}${g}${i}${s}]`));
  console.log("aBc".replace(/b/i, (m) => m.toUpperCase() + "!"), "x".replaceAll(/x/g, "y"), "camelCaseString".replace(/([A-Z])/g, (_, c) => "_" + c.toLowerCase()));
  console.log("a1b22c333".match(/\d+/g), "abc".match(/\d/g), show("a1b2".match(/\d/)));
  console.log([..."k1=v1;k2=v2".matchAll(/(\w+)=(\w+)/g)].map((m) => [m[1], m[2], m.index]));
  console.log("a, b ,c".split(/\s*,\s*/), "abc".split(/(b)/), "abc".split(/(?:)/), "".split(/x/), "".split(/(?:)/), "a1b2c3".split(/\d/, 2));
  console.log("hello world".search(/o\b/), "x".search(/y/));
  const g = /a/g;
  console.log(g.test("aa"), g.lastIndex, g.test("aa"), g.lastIndex, g.test("aa"), g.lastIndex);
  for (const start of [NaN, -1, 1.5, "1", undefined, 9, Infinity]) {
    g.lastIndex = start as number;
    console.log(start, g.test("aa"), g.lastIndex);
  }
  const frozen = Object.freeze(/a/g);
  try { frozen.test("a"); } catch (e) { console.log((e as Error).name); }
  const patched = Object.defineProperty(/b*/y, "lastIndex", { value: 1, writable: false });
  try { patched.test("abb"); } catch (e) { console.log((e as Error).name); }
  console.log("aabba".replace(/a*/g, "-"), "é<&\u2028".replace(/[<\u2028]/g, (c) => `[${c.charCodeAt(0)}]`), "a  b c".split(/\s+/), /^[a-z_]\w*$/.exec("snake_1"));
  const y = /foo/y;
  y.lastIndex = 3;
  console.log(y.test("barfoo"), y.lastIndex, y.test("barfoo"), y.lastIndex);
  console.log(/^b/m.test("a\nb"), /a.b/.test("a\nb"), /a.b/s.test("a\nb"), /\u{1F600}/u.test("😀"), /^.$/u.test("😀"), /^.$/.test("😀"), "😀".match(/./gu)!.length);
  console.log(/(?<=\$)\d+/.exec("cost $42")![0], /(?<!\$)\b\d+/.exec("cost $42 17")![0], /a(?=b)/.exec("acab")!.index, /a(?!b)/.exec("abac")!.index);
  console.log(/(a+)+b/.test("aaaaaaaaaaaaaaaaab"), /(\w)\1/.exec("hello")![0], /(?<q>['"]).*?\k<q>/.exec(`say "it's"`)![0]);
  console.log(/a{2,3}/.exec("aaaa")![0], /a{2,3}?/.exec("aaaa")![0], /[^\d\s]+/.exec("12 ab!")![0], /[\w-]+/.exec("foo-bar baz")![0], /\bfoo\b/.test("a foo b"));
  console.log(String(/a\/b[/]/gi), /x/gimsuy.flags, /x/.source, new RegExp("a/b").source, new RegExp("").source, new RegExp("\n").source, RegExp(/x/g).flags, new RegExp(/x/g, "i").flags);
  console.log(/x/g, [/y/i], { re: /z/ }, Object.prototype.toString.call(/x/), typeof /x/, /x/ instanceof RegExp);
  const d = /(?<first>a)(b)?/d.exec("xab")!;
  console.log(d.indices![0], d.indices![2], d.indices!.groups);
  for (const bad of ["(", "[", "*", "a{2,1}", "\\", "(?<n>a)(?<n>b)"]) {
    try { new RegExp(bad); console.log("valid", bad); } catch (e) { console.log((e as Error).name, (e as Error).message.split(": ")[1]); }
  }
  try { new RegExp("a", "gg"); } catch (e) { console.log(String(e)); }
  console.log("İstanbul".toLowerCase().length, /\p{L}+/u.exec("123 héllo")![0], /\p{Script=Greek}/u.test("α"), /[\p{L}--[a-z]]/v.test("a"), /É/i.test("é"));
  console.log("aaa".lastIndexOf("a"), "x".padStart(3, "ab"), "tEST".at(-1), "a\tb".split("\t"));
  class Custom extends RegExp { [Symbol.replace](s: string, r: any) { return "custom:" + super[Symbol.replace](s, r); } }
  console.log("abc".replace(new Custom("b"), "X"), new Custom("b", "g"));
  const emails = "a@b.co, not-an-email, first.last+tag@sub.example.org".match(/[\w.+-]+@[\w-]+(?:\.[\w-]+)+/g);
  console.log(emails);
  const tokens = [..."let x = 3.14 + foo(bar);".matchAll(/\s*(?:(?<num>\d+(?:\.\d+)?)|(?<id>[a-z_]\w*)|(?<op>[-+*/=();]))/gi)].map((m) => Object.entries(m.groups!).find(([, v]) => v)!.join(":"));
  console.log(tokens.join(" "));
}
