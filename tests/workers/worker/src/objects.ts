import { DurableObject, env as settings, exports, RpcStub, RpcTarget, WorkerEntrypoint } from "cloudflare:workers";
import type { Env, Route } from "./environment.js";

abstract class Named<E> extends DurableObject<E> {
  abstract readonly kind: string;

  /** A method that `Counter` has from another class. */
  describe(): string {
    return `${this.kind} ${this.ctx.id.name}`;
  }
}

interface Row {
  [column: string]: SqlStorageValue;
  at: number;
  note: string;
}

interface Copied {
  [name: string]: any;
}

export class Counter extends Named<Env> {
  readonly kind = "counter";
  #count = 0;

  constructor(context: DurableObjectState, env: Env) {
    super(context, env);
    context.blockConcurrencyWhile(async () => {
      this.#count = (await context.storage.get<number>("count")) ?? 0;
      context.storage.sql.exec("CREATE TABLE IF NOT EXISTS notes (at INTEGER PRIMARY KEY, note TEXT)");
    });
  }

  get count(): number {
    return this.#count;
  }

  async add(amount: number): Promise<number> {
    this.#count += amount;
    await this.ctx.storage.put("count", this.#count);
    return this.#count;
  }

  note(...notes: string[]): Row[] {
    const { sql } = this.ctx.storage;
    this.ctx.storage.transactionSync(() => {
      for (const note of notes) sql.exec("INSERT INTO notes (note) VALUES (?)", note);
    });
    return [...sql.exec<Row>("SELECT at, note FROM notes ORDER BY at")];
  }

  fail(): never {
    throw new RangeError("out of range");
  }

  /** Sends a copy back, which has gone from one side to the other four times. */
  echo(value: Copied): Copied {
    return value;
  }

  each(callback: (value: number) => Promise<number>): Promise<number[]> {
    return Promise.all([1, 2, 3].map((value) => callback(value)));
  }

  async later(): Promise<number | null> {
    await this.ctx.storage.setAlarm(Date.now() + 10);
    return typeof (await this.ctx.storage.getAlarm()) === "number" ? 1 : null;
  }

  async alarm(): Promise<void> {
    await this.add(100);
  }

  async fetch(request: Request): Promise<Response> {
    return Response.json([request.method, new URL(request.url).pathname, await request.text(), this.env.NAME]);
  }
}

class Session extends RpcTarget {
  #seen: string[] = [];

  constructor(readonly user: string) {
    super();
  }

  get seen(): string[] {
    return this.#seen;
  }

  see(what: string): Session {
    this.#seen.push(`${this.user} ${what}`);
    return this;
  }
}

/** Another entry for other Workers. */
export class Accounts extends WorkerEntrypoint<Env> {
  open(user: string): Session {
    return new Session(user);
  }

  async stored(name: string): Promise<string | null> {
    await this.env.KV.put(name, `account of ${name}`);
    return this.env.KV.get(name);
  }

  override fetch(): Response {
    return new Response(`accounts of ${this.env.NAME}`, { status: 201 });
  }
}

const counter = (env: Env, name: string) => env.COUNTER.get(env.COUNTER.idFromName(name));

export const objects: Record<string, Route> = {
  "/object": async (_, env) => {
    const stub = counter(env, "a");
    return Response.json([await stub.add(1), await stub.add(2), await stub.count, await stub.describe()]);
  },

  "/object/again": async (_, env) => Response.json([await counter(env, "a").add(1), await counter(env, "b").count]),

  "/object/sql": async (_, env) => Response.json(await counter(env, "a").note("one", "two")),

  "/object/fetch": (_, env) => counter(env, "a").fetch("https://object/path", { method: "PUT", body: "body" }),

  "/object/error": async (_, env) => {
    try {
      await counter(env, "a").fail();
    } catch (error) {
      return Response.json([error instanceof RangeError, String(error)]);
    }
    return new Response("no error");
  },

  "/object/copies": async (_, env) => {
    const shared = { is: "shared" };
    const list: unknown[] = [shared, shared];
    list.push(list);
    const views = [new Uint8Array([1, 2]), new Float64Array([0.5]), new DataView(new ArrayBuffer(3)), new BigInt64Array([-1n])];
    // The declared types of stubs can't follow values of any type.
    const stub = counter(env, "a") as unknown as { echo(value: Copied): Promise<Copied> };
    const own = await stub.echo({
      list,
      views,
      buffer: Uint8Array.of(7, 8).buffer,
      map: new Map<unknown, unknown>([["shared", shared], [1, new Set(["in", "a", "set"])]]),
      pattern: /a+(b)?/giu,
      date: new Date(86_400_000),
      errors: [new TypeError("own"), new Error("outer", { cause: new RangeError("inner") })],
      primitives: [undefined, null, 1.5, -0, NaN, 2n ** 70n, "\ud800 ä 😀", true],
    });
    const { map, pattern, date, buffer } = own;
    return Response.json([
      own.list[0] === own.list[1],
      own.list[2] === own.list,
      own.views.map((view: ArrayBufferView) => [view.constructor.name, ...new Uint8Array(view.buffer as ArrayBuffer)]),
      [...new Uint8Array(buffer)],
      [map instanceof Map, map.get("shared") === own.list[0], [...map.get(1)]],
      [pattern instanceof RegExp, String(pattern), pattern.exec("xAAb")?.[1]],
      [date instanceof Date, date.toISOString()],
      own.errors.map((error: Error) => [error instanceof TypeError, String(error), String(error.cause)]),
      own.primitives.map((value: unknown) => [typeof value, Object.is(value, -0), String(value)]),
      Object.keys(own),
    ]);
  },

  "/object/callback": async (_, env) => Response.json(await counter(env, "a").each(async (value) => value * 10)),

  "/object/alarm": async (_, env) => {
    const stub = counter(env, "alarm");
    const isSet = await stub.later();
    for (let tries = 0; tries < 100 && (await stub.count) === 0; tries++) await scheduler.wait(10);
    return Response.json([isSet, await stub.count]);
  },

  "/object/id": (_, env) => {
    const id = env.COUNTER.idFromName("a");
    return Response.json([id.toString().length, id.equals(env.COUNTER.idFromString(`${id}`)), id.name]);
  },

  "/entrypoint": async (_, env) => {
    using session = await env.ACCOUNTS.open("ada");
    using seen = await session.see("one").see("two");
    return Response.json([await seen.seen, await env.ACCOUNTS.stored("ada")]);
  },

  "/entrypoint/fetch": (_, env) => env.ACCOUNTS.fetch("https://accounts"),

  "/entrypoint/exports": async () => {
    const { Accounts: own } = exports as unknown as { Accounts: Service<Accounts> };
    return Response.json([await own.stored("bob"), (settings as unknown as Env).NAME]);
  },

  "/stub": async () => {
    using stub = new RpcStub(new Session("eve"));
    await stub.see("local");
    return Response.json(await stub.seen);
  },
};
