import { area } from './shapes.js';

const make = (create) => ({ value: create(), area });
function multiply(left, right) {
  return left * right;
}
export { make, multiply, area as default };
