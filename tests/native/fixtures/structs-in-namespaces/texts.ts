import './late.js';
import './squares.js';

// Neither runs code from texts, nor can this import any module but one.
export const describe = (it: { value: unknown }) => (it.value instanceof Function ? 'function' : typeof it.value);
const get = (name: string) => import(name);
export const load = () => get('./late.js');
