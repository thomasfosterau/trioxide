// Where `workers-rs` calls a program that runs as a Cloudflare Worker. A module that trioxide adds
// to the program calls `start` with the exports of its entry.

import { fromResponse, toEngine, toProgram } from 'internal/workers/bridge';
import { Response } from 'internal/fetch/response';
import { set_hooks } from 'native:workers';

let worker;
/** The program's `env` and `ctx`: an isolate has one environment, and each event a context. */
let environment;

export function start(namespace) {
  worker = namespace;
}

async function handle(kind, event, env, context) {
  const handlers = worker.default;
  if (typeof handlers?.[kind] !== 'function') throw new TypeError(`Handler does not export a ${kind}() function.`);
  environment ??= toProgram(env);
  const answer = await handlers[kind](toProgram(event), environment, toProgram(context));
  if (kind !== 'fetch') return undefined;
  if (!(answer instanceof Response)) {
    throw new TypeError(
      "Incorrect type for Promise: the Promise did not resolve to 'Response'.",
    );
  }
  return fromResponse(answer);
}

set_hooks(
  (kind, event, env, context, resolve, reject) => {
    handle(kind, event, env, context).then(resolve, (error) => reject(toEngine(error)));
  },
  toProgram,
);
