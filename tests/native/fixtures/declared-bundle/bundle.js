// src/money.ts
const join$1 = (left, right) => `${left} ${right}`;
function format({ amount, currency, note = "none" }, digits = 2) {
	const parts = {
		amount,
		digits
	};
	amount += 1;
	return join$1(join$1(amount.toFixed(digits), currency), note + JSON.stringify(parts));
}
function guessed(value) {
	const text = value;
	return `${text}` + (text + text);
}
// src/names.js
/**
* @param {string} left
* @param {number} count
* @param {boolean} [loud]
*/
function repeat(left, count, loud) {
	let text = "";
	for (let index = 0; index < count; index += 1) text += join(left, index);
	return loud ? text.toUpperCase() : text;
}
/** @param {string} left @param {number} right */
function join(left, right) {
	return left + right + ";";
}
/** @param {any} value */
function cast(value) {
	const count = value;
	const inner = value.size;
	return `${count + count} ${inner + inner}`;
}
const names = JSON.parse("{\"a\":\"Ada\",\"b\":\"Bob\"}");
/**
* @param {string} key
* @returns {string}
*/
function named(key) {
	return names[key];
}
/** @param {string} key @returns {string} */
function found(key) {
	return names[key] ?? null;
}
/** @param {string} key */
function search(key) {
	return found(key) === null ? "nobody" : found(key);
}
/** The text of a function with types, which are only in its comment. */
function source() {
	return `${named}`;
}
// src/untyped.js
function plus(left = 1, right = left) {
	let sum = 0;
	sum = left + right;
	return sum + sum;
}
// src/loose.js
/** @param {string} name */
const greet = (name) => "hello " + name;
/** @param {{ name: string | null }} user */
function welcome(user) {
	return greet(user.name) + greet(user.name);
}
export { cast, format, guessed, named, plus, repeat, search, source, welcome };

//# sourceMappingURL=bundle.js.map