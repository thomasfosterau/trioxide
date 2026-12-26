// What `node:process` asks the system, in a Cloudflare Worker, which has no processes.

import { global, invoke, toProgram } from 'internal/workers/bridge';
import { environment, kind } from 'native:workers';

const { process } = globalThis;

// Text is as it is in the Worker's settings, and JSON is text again. Bindings aren't there.
const isBinding = (value) => typeof value === 'function'
  || (typeof value === 'object' && value !== null && !['array', 'object'].includes(kind(value)));
const settings = environment();
for (const name of toProgram(invoke(global('Object'), 'keys', settings))) {
  const value = invoke(global('Reflect'), 'get', settings, name);
  if (isBinding(value)) continue;
  process.env[name] = typeof value === 'string' ? value : JSON.stringify(toProgram(value));
}

export function abort() {
  throw new Error('process.abort is not available in a Worker');
}
export const architecture = () => 'x64';
export const change_directory = () => false;
export const executable = () => '';
/** The number of `ESRCH`, as there is no process to send it to. */
export const kill = () => 3;
export function listen() {}
export const parent = () => 0;
export function unwatch() {}
/** Signals never come, but listening for them is fine. */
export const watch = () => true;
