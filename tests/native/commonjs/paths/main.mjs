// Modules that are loaded by paths which only running the program tells.

const names = ['./parts/first.mjs', './parts/second.mjs'];
for (const name of names) {
  const module = await import(name);
  console.log(module, module.default);
}
let start = './parts/';
const end = 'third.mjs';
console.log((await import(start + end)).own, (await import(`${start}fourth.mjs`)).default);
console.log((await import((start += 'fifth.mjs'))).default, start);
console.log((await import(names[0])).counter() + (await import(names[0])).counter());
try {
  await import(process.argv.length > 100 ? names[0] : './parts/missing.mjs');
} catch (error) {
  console.log(error.name);
}

// An index far from the others.
const long = [];
for (let index = 1; index < 2 ** 32; index *= 2) long[index - 1] = index;
globalThis.long = long;
console.log(long.length, Object.keys(globalThis.long).length, globalThis.long[2 ** 31 - 1]);

// A function can read a variable before it has its value.
globalThis.early = function () {
  function read() {
    return value;
  }
  const before = read();
  if (globalThis.missing) return 1;
  var value = 1;
  return [before, read()];
};
console.log(globalThis.early());
