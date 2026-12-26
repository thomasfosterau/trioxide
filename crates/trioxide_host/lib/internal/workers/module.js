// `cloudflare:workers`, which is the engine's.

import { bindings, toProgram, toProxy } from 'internal/workers/bridge';
import { get, module } from 'native:workers';

export { DurableObject, RpcTarget, WorkerEntrypoint, WorkflowEntrypoint } from 'internal/workers/bases';

const own = module();

export const env = bindings();
/** Not yet all of them are there, as those of the entry come last. */
export const exports = toProxy(get(own, 'exports'), false);
export const RpcStub = toProgram(get(own, 'RpcStub'));
export const waitUntil = toProgram(get(own, 'waitUntil'));
