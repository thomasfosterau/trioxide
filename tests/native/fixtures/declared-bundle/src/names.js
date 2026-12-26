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
