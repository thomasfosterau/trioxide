// The settings of a Cloudflare Worker, for `node:process`.

import { global, invoke, toProgram } from 'internal/workers/bridge';
import { get, kind, module } from 'native:workers';

const { process } = globalThis;

// Text is as it is in the Worker's settings, and JSON is text again. Bindings aren't there.
const isBinding = (value) => typeof value === 'function'
  || (typeof value === 'object' && value !== null && !['array', 'object'].includes(kind(value)));
const settings = get(module(), 'env');
for (const name of toProgram(invoke(global('Object'), 'keys', settings))) {
  const value = get(settings, name);
  if (isBinding(value)) continue;
  process.env[name] = typeof value === 'string' ? value : JSON.stringify(toProgram(value));
}
