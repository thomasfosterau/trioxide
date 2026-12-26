// Written without strict types: a `string` that can be `null`.

/** @param {string} name */
const greet = (name) => 'hello ' + name;

/** @param {{ name: string | null }} user */
export function welcome(user) {
  return greet(user.name) + greet(user.name);
}
