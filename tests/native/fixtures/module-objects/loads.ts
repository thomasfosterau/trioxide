import './late.js';
import * as used from './used.js';
import { label } from './used.js';

export * as groups from './groups.js';
export { used };
export const picked = (it: { name: string }) => label(it);

const get = (name: string) => import(name);
export const load = () => get('./late.js');

function any(name: string): Promise<object> {
  return import(name);
}
export const loadAny = async (name: string) => {
  try {
    return Object.keys(await any(name)).join();
  } catch {
    return 'none';
  }
};
