// `fetch` of a program that runs as a Cloudflare Worker, which is the engine's.

import { Request } from 'internal/fetch/request';
import { fromRequest, global, toProgram } from 'internal/workers/bridge';
import { define_global } from 'native:global';
import { apply } from 'native:workers';

async function fetch(input, init = undefined) {
  const request = new Request(input, init);
  return toProgram(apply(global('fetch'), undefined, [fromRequest(request, init?.cf ?? input?.cf)]));
}
define_global('fetch', fetch, true);
