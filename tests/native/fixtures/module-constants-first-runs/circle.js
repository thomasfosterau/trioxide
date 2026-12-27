// A module that runs before the one it imports from.
import { read, shape } from './round.js';

export const seen = [];
for (const run of [() => read(), () => shape().size()]) {
  try {
    seen.push(String(run()));
  } catch (error) {
    seen.push(error.name);
  }
}
