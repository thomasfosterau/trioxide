// Types in comments.

/**
 * @param {string} left
 * @param {number} count
 * @param {boolean} [loud]
 */
export function repeat(left, count, loud) {
  let text = '';
  for (let index = 0; index < count; index += 1) text += join(left, index);
  return loud ? text.toUpperCase() : text;
}

/** @param {string} left @param {number} right */
function join(left, right) {
  return left + right + ';';
}

/** @param {any} value */
export function cast(value) {
  // Another wrong guess.
  const count = /** @type {number} */ (value);
  const inner = /** @type {{ size: number }} */ (value).size;
  return `${count + count} ${inner + inner}`;
}

const names = JSON.parse('{"a":"Ada","b":"Bob"}');

/**
 * @param {string} key
 * @returns {string}
 */
export function named(key) {
  return names[key];
}

/** @param {string} key @returns {string} */
function found(key) {
  return names[key] ?? null;
}

/** @param {string} key */
export function search(key) {
  // It says that this is never `null`.
  return found(key) === null ? 'nobody' : found(key);
}

/** The text of a function with types, which are only in its comment. */
export function source() {
  return `${named}`;
}
