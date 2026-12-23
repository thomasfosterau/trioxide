// Every function of Math, called directly (which the compiler resolves) and as a value. The
// results are printed in full, so their last bits count.

const values = [0, -0, 1, -1, 0.5, 3, 6, 11, 22, 355, 0.1, -0.7, 1.5, 2.718281828459045, 1e-10, 12345.678, 1e22, -1e300, 5e-324, NaN, Infinity, -Infinity];
for (let i = 0; i < 60; i++) values.push(Math.sqrt(i) * 1.7 - 5, i * 97.3 + 0.01);

function direct(x: number): number[] {
  return [
    Math.sin(x), Math.cos(x), Math.tan(x), Math.asin(x), Math.acos(x), Math.atan(x),
    Math.sinh(x), Math.cosh(x), Math.tanh(x), Math.asinh(x), Math.acosh(x), Math.atanh(x),
    Math.exp(x), Math.expm1(x), Math.log(x), Math.log1p(x), Math.log2(x), Math.log10(x), Math.cbrt(x),
  ];
}

const names = [
  "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
  "exp", "expm1", "log", "log1p", "log2", "log10", "cbrt",
] as const;

export function main(): void {
  for (const x of values) {
    const results = direct(x);
    console.log(x, results.join(" "));
    console.log(names.every((name, i) => Object.is(Math[name](x), results[i])));
    console.log([2, 0.5, 3, -1, 1.1, -2.5].map((y) => `${x ** y} ${Math.pow(Math.abs(x), y)} ${Math.atan2(y, x)}`).join(" "));
  }
  // An exponent beyond 2^31, for bases close to 1.
  console.log((1 + 2 ** -32) ** (2 ** 32 + 1), (1 - 2 ** -40) ** 2 ** 41, 1.5 ** 2 ** 40, 0.5 ** 2 ** 40);
}
