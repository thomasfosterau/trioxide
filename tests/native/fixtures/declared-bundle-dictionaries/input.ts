// A bundle whose source map says what the assignments with calculated names can reach. It was made
// with `rolldown src/form.ts --file bundle.js --sourcemap`.
import { Form, put } from './bundle.js';

export function main(): void {
  const form = new Form<{ first: string; last: string }>(JSON.parse('{"metas":{}}'));
  form.listeners.push((state) => {
    console.log(Object.keys(state as object).join(), JSON.stringify(state));
  });
  form.set('first', true);
  form.set('last', false);
  form.clear('first');
  form.time('blur', 3);
  console.log(JSON.stringify(form.metas), JSON.stringify(form.timers), form.state.count);
  const texts = { a1: 'one' };
  console.log(put(texts, 'a', 'two'), texts.a1);
}
