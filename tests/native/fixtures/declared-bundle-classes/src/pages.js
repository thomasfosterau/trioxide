import { Renderer, State } from './renderer.js';

/** @typedef {(renderer: Renderer, props: { name: string }) => void} Component */

/** @type {Component[]} */
const pages = [
  (renderer, props) => renderer.push(`hello ${props.name}`),
  (renderer, props) => {
    renderer.push('<');
    renderer.child((inner) => {
      inner.push(`${props.name} at ${inner.depth()}`);
      inner.child((last) => last.push(String(last.depth())));
    });
    renderer.push('>');
  },
];

/** @param {number} page @param {string} name */
export function render(page, name) {
  const renderer = new Renderer(new State());
  pages[page](renderer, { name });
  return Renderer.join(renderer);
}

/** @param {any} value */
export function sizes(value) {
  /** @type {Renderer} */
  const renderer = value;
  return Renderer.size(renderer) + Renderer.size(null);
}

/** Its type is a guess, and wrong. @param {unknown} value */
export function guessed(value) {
  const renderer = /** @type {Renderer} */ (value);
  return typeof renderer.push;
}

export { Renderer, State };
