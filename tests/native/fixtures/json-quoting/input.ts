// What `JSON.stringify` escapes, at every place in a string.

export function main(): void {
  const parts = ['"', "\\", "\n", "\0", "\x1f", "\b\t\f\r", "\x7f", "é", "ÿ", "€", "😀", "\ud800", "\udc00", "\u2028", "/"];
  for (const part of parts) {
    console.log(JSON.stringify([part, `${part}after`, `before${part}`, `a${part}b${part}${part}c`]));
  }
  console.log(JSON.stringify(parts.join("plain")), JSON.stringify(""), JSON.stringify("nothing special here"));
  let nested: any = { 'a "key"': [1, "x\\y"] };
  for (let i = 0; i < 4; i++) nested = JSON.stringify(nested);
  console.log(nested);
  for (let i = 0; i < 4; i++) nested = JSON.parse(nested);
  console.log(nested);
  const long = "0123456789abcdef".repeat(10);
  for (const at of [0, 1, 15, 16, 31, 63, 64, 159, 160]) {
    const text = `${long.slice(0, at)}"${long.slice(at)}`;
    console.log(JSON.stringify(text).length, JSON.parse(JSON.stringify(text)) === text);
  }
  // Properties of objects of any type: names and texts of all kinds, and what is left out.
  const mixed: any = {
    a: "short", bcdefghij: "a longer text of forty code units, or so", "quo\"te": "x", tab: "a\tb", "é": "ü", "→": "wide", 7: 1.5,
    left: undefined, called() {}, symbol: Symbol("s"), none: null, yes: true, no: false, nan: NaN, large: 1e21, small: -0, minus: -12,
    list: [undefined, "x", 1, null, [], {}], boxed: Object("boxed"), date: new Date(0),
  };
  console.log(JSON.stringify(mixed), JSON.stringify(mixed, null, 2), JSON.stringify({ left: undefined, a: "→", b: "latin" }));
  console.log(JSON.stringify(mixed, (key, value) => (typeof value === "string" ? value + key : value)), JSON.stringify(mixed, ["a", "left", "list"]));
  console.log(JSON.stringify(mixed, (key, value) => (value === undefined ? "was undefined" : value)));
}
