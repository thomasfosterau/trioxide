import './late.js';
import './squares.js';

// Neither runs code from texts, nor can this import any module but one.
export const describe = (it: { value: unknown }) => (it.value instanceof Function ? 'function' : typeof it.value);
const get = (name: string) => import(name);
export const load = () => get('./late.js');
// `arguments` of another function can't change `name`.
export function count(..._: unknown[]): number {
  return arguments.length;
}
