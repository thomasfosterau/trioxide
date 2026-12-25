// node:test/reporters

import { dot } from 'internal/test/reporters/dot';
import { junit } from 'internal/test/reporters/junit';
import { LcovReporter } from 'internal/test/reporters/lcov';
import { SpecReporter } from 'internal/test/reporters/spec';
import { tap } from 'internal/test/reporters/tap';

export function spec(...args) {
  return new SpecReporter(...args);
}

export const lcov = new LcovReporter();

export { dot, junit, tap };
export default { dot, junit, spec, tap, lcov };
