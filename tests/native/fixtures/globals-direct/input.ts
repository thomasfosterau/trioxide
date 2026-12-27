/** Global functions that Rust code can call without looking them up. */
export function main(): void {
  const texts = ["12", " 0x1f ", "1e3x", "", "-0", "abc", "Infinity", "077", "1_000"];
  for (const text of texts) {
    console.log(
      JSON.stringify(text),
      Number(text),
      parseFloat(text),
      Number.parseInt(text),
      parseInt(text, 16),
      parseInt(text, 2),
      parseInt(text, 0),
      parseInt(text, 1),
    );
  }
  const numbers = [0, -0, 1.5, NaN, -Infinity, 1e21, 2 ** 53];
  for (const number of numbers) {
    console.log(
      String(number),
      Number(number),
      isNaN(number),
      isFinite(number),
      Number.isNaN(number),
      Number.isFinite(number),
      Number.isInteger(number),
    );
  }
  const others: unknown[] = [undefined, null, true, "7", 9n, [5], { valueOf: () => 6 }];
  for (const other of others) {
    console.log(Number(other), String(other), Number.isNaN(other));
  }
  const missing: string | undefined = texts[99];
  console.log(Number(missing), String(missing), Number(texts.length > 3), String(Symbol("s")));
  try {
    console.log(Number(Symbol("s")));
  } catch (error) {
    console.log(String(error));
  }
  remembered();
  randoms();
}

/** The last match can be asked for. */
function remembered(): void {
  /b(.)/.test("abc");
  console.log(RegExp.$1, RegExp.lastMatch);
  const global = /a/g;
  console.log(global.test("aa"), global.lastIndex, global.test("aa"), global.test("aa"));
}

/** Each call of `Math.random` gives something else. */
function randoms(): void {
  const { random } = Math;
  const found = new Set<number>();
  const counts = [0, 0, 0, 0];
  for (let i = 0; i < 1000; i++) {
    const it = Math.random();
    const index = Math.floor(random() * 4);
    counts[index] = counts[index]! + 1;
    if (it >= 0 && it < 1) found.add(it);
  }
  console.log(found.size, counts.every((count) => count > 100), Math.random() === Math.random());
  let calls = 0;
  // An argument is still evaluated.
  const given = (Math.random as (seed: number) => number)(++calls);
  console.log(given < 1, calls);
}
