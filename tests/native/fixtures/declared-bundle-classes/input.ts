// A bundle whose original files declare classes, in comments too. `bundle.js` was made with
// `rolldown src/index.js --file bundle.js --sourcemap`.
import { Counter, Renderer, State, count, guessed, render, sizes } from './bundle.js';

export function main(): void {
  console.log(render(0, 'Ada'), render(1, 'Bob'));
  const renderer = new Renderer(new State());
  renderer.push('a');
  renderer.child((inner: { push(text: string): void }) => inner.push('b'));
  console.log(sizes(renderer), Renderer.join(renderer), renderer.depth());
  console.log(guessed({ push: 1 }), guessed(renderer));
  console.log(count(new Counter()), Object.keys(renderer), renderer.global.title.length);
  try {
    console.log(sizes({}));
  } catch (error) {
    console.log(error instanceof TypeError);
  }
}
