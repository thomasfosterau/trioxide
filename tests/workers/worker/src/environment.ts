import type { Accounts, Counter } from "./objects.js";

/** What the Worker is configured with. */
export interface Env {
  NAME: string;
  SETTINGS: { retries: number; hosts: string[] };
  KV: KVNamespace;
  BUCKET: R2Bucket;
  DB: D1Database;
  QUEUE: Queue<Message>;
  OTHER: Fetcher;
  COUNTER: DurableObjectNamespace<Counter>;
  ACCOUNTS: Service<Accounts>;
}

export interface Message {
  text: string;
  at: Date;
  tags: Map<string, number>;
}

export type Route = (request: Request, env: Env, context: ExecutionContext) => Promise<Response> | Response;
