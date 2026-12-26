import assert from "node:assert";
import strict from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { Buffer } from "node:buffer";
import { createCipheriv, createHash, createHmac, pbkdf2, randomBytes, randomUUID, timingSafeEqual } from "node:crypto";
import { Console } from "node:console";
import { channel } from "node:diagnostics_channel";
import { EventEmitter, once } from "node:events";
import path from "node:path";
import posix from "node:path/posix";
import win32 from "node:path/win32";
import { performance } from "node:perf_hooks";
import process from "node:process";
import punycode from "node:punycode";
import querystring from "node:querystring";
import { Readable, Transform } from "node:stream";
import { text } from "node:stream/consumers";
import { pipeline } from "node:stream/promises";
import { ReadableStream as WebStream } from "node:stream/web";
import { StringDecoder } from "node:string_decoder";
import timers from "node:timers";
import { setTimeout as wait } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { format, getSystemErrorName, inspect, promisify, types } from "node:util";
import { isPromise } from "node:util/types";
import { deflateRaw, gunzipSync, gzip, inflateRawSync } from "node:zlib";
import type { Route } from "./environment.js";

/** Read while the module is evaluated, before any request. */
const NAME = process.env.NAME;

const storage = new AsyncLocalStorage<string>();

async function stored(env: { KV: KVNamespace }): Promise<string | undefined> {
  await wait(1);
  await env.KV.get("nothing");
  return storage.getStore();
}

export const node: Record<string, Route> = {
  "/node/buffer": async (request) => {
    const buffer = Buffer.from(await request.arrayBuffer());
    const decoder = new StringDecoder("utf8");
    return Response.json([
      buffer.toString("base64url"),
      buffer.subarray(0, 4).toString("hex"),
      Buffer.concat([buffer, Buffer.from("!")]).length,
      decoder.write(buffer.subarray(0, 1)) + decoder.end(buffer.subarray(1)),
    ]);
  },

  "/node/buffer/sent": () => new Response(Buffer.from("a buffer")),

  "/node/process": () =>
    Response.json({
      NAME,
      own: process.env.NAME,
      binding: typeof process.env.KV,
      missing: process.env.MISSING,
      settings: process.env.SETTINGS,
      platform: process.platform,
      same: process === globalThis.process,
      cwd: process.cwd(),
    }),

  "/node/storage": async (_, env) => {
    const both = await Promise.all(["a", "b"].map((name) => storage.run(name, () => stored(env))));
    return Response.json([both, storage.getStore()]);
  },

  "/node/crypto": async () => {
    const key = await promisify(pbkdf2)("password", "salt", 10, 16, "sha256");
    const cipher = createCipheriv("aes-128-gcm", key, Buffer.alloc(12));
    const sealed = Buffer.concat([cipher.update("secret", "utf8"), cipher.final(), cipher.getAuthTag()]);
    return Response.json([
      createHash("sha256").update("text").digest("hex"),
      createHash("md5").update("text").digest("base64"),
      createHmac("sha1", "key").update("text").digest("hex"),
      key.toString("hex"),
      sealed.toString("hex"),
      randomBytes(8).length,
      randomUUID().length,
      timingSafeEqual(Buffer.from("a"), Buffer.from("a")),
    ]);
  },

  "/node/events": async () => {
    const emitter = new EventEmitter();
    const event = once(emitter, "ready");
    process.nextTick(() => emitter.emit("ready", 1, 2));
    const heard: unknown[] = [];
    channel("own").subscribe((message) => heard.push(message));
    channel("own").publish("published");
    return Response.json([await event, heard, emitter.listenerCount("ready")]);
  },

  "/node/stream": async (request) => {
    const chunks: string[] = [];
    const upper = new Transform({
      transform: (chunk, _, done) => done(null, String(chunk).toUpperCase()),
    });
    await pipeline(Readable.from([await request.text(), " and more"]), upper, async (source) => {
      for await (const chunk of source) chunks.push(String(chunk));
    });
    return Response.json(chunks);
  },

  "/node/stream/web": (request) => {
    const upper = new Transform({
      transform: (chunk, _, done) => done(null, Buffer.from(String(chunk).toUpperCase())),
    });
    const body = Readable.fromWeb(request.body as never).pipe(upper);
    return new Response(Readable.toWeb(body) as ReadableStream<Uint8Array>);
  },

  "/node/zlib": async () => {
    const packed = await promisify(gzip)("squeeze ".repeat(100));
    const raw = await promisify(deflateRaw)(Buffer.from("raw"));
    return Response.json([gunzipSync(packed).toString().length, packed.length < 100, inflateRawSync(raw).toString()]);
  },

  "/node/text": () =>
    Response.json([
      path.join("a", "..", "b", "c.txt"),
      path.posix.extname("a.tar.gz"),
      querystring.stringify({ a: [1, 2], b: "ü" }),
      fileURLToPath("file:///a%20b"),
      format("%s %d %j", "a", 1.5, { b: 1 }),
      inspect({ a: new Map([["b", [1, 2]]]) }, { compact: true }),
      types.isDate(new Date()),
      getSystemErrorName(-2),
    ]),

  "/node/assert": () => {
    try {
      assert.strictEqual(1, 2);
    } catch (error) {
      return Response.json([error instanceof assert.AssertionError, (error as { code: string }).code]);
    }
    return new Response("passed");
  },

  /** The modules that nothing above needs. */
  "/node/others": async () => {
    const immediate = await new Promise((resolve) => timers.setImmediate(resolve, "immediate"));
    return Response.json([
      strict.deepEqual === assert.deepStrictEqual,
      typeof Console,
      posix.join("/a", "../b"),
      win32.join("C:\\a", "..", "b"),
      typeof performance.now(),
      punycode.toASCII("mañana.com"),
      await text(Readable.from(["a", "b"])),
      (WebStream as unknown) === ReadableStream,
      isPromise(Promise.resolve()),
      immediate,
    ]);
  },
};
