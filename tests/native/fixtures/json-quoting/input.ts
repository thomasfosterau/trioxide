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
}
