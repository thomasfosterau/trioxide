// What bundlers write for the `require` of files that they put in an ES module.
import { createRequire as __createRequire } from 'node:module';

function __require() {
  const require = __createRequire(import.meta.url);
  __require = () => require;
  return require;
}

const early = __createRequire(import.meta.url);

export const required = [
  (/* @__PURE__ */ __require())('querystring').stringify({ a: 1 }),
  __require()('./only-bundled.cjs'),
  early('os').EOL,
];
