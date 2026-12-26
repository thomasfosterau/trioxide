// The classes of `cloudflare:workers` that programs extend. workerd calls the methods of classes that
// extend its own by name, so each has its counterpart there (`internal/workers/bridge`).

class Entrypoint {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
  }
}

export class DurableObject extends Entrypoint {}
export class WorkerEntrypoint extends Entrypoint {}
export class WorkflowEntrypoint extends Entrypoint {}
export class RpcTarget {}

export const BASES = { DurableObject, RpcTarget, WorkerEntrypoint, WorkflowEntrypoint };
