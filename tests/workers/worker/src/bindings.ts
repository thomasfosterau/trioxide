import type { Env, Message, Route } from "./environment.js";

interface User {
  id: number;
  name: string;
  score: number | null;
}

/** Adds a line to what happened outside of requests. */
export async function history(env: Env, line: string): Promise<void> {
  const before = (await env.KV.get("history")) ?? "";
  await env.KV.put("history", `${before}${line}\n`);
}

export async function consume(batch: MessageBatch<Message>, env: Env): Promise<void> {
  for (const { body, attempts, ack } of batch.messages.map((message) => ({
    body: message.body,
    attempts: message.attempts,
    ack: () => message.ack(),
  }))) {
    await history(env, `${batch.queue}: ${body.text} ${body.at.toISOString()} ${body.tags.get("a")} ${attempts}`);
    ack();
  }
}

export const bindings: Record<string, Route> = {
  "/kv": async (_, env) => {
    await env.KV.put("text", "value", { metadata: { version: 2 } });
    await env.KV.put("json", JSON.stringify({ nested: [1, 2, { deep: true }] }));
    await env.KV.put("bytes", new Uint8Array([1, 2, 3]));
    const { value, metadata } = await env.KV.getWithMetadata<{ version: number }>("text");
    const json = await env.KV.get<{ nested: unknown[] }>("json", "json");
    const bytes = await env.KV.get("bytes", "arrayBuffer");
    const { keys, list_complete } = await env.KV.list({ prefix: "" });
    await env.KV.delete("text");
    return Response.json({
      value,
      version: metadata?.version,
      json,
      bytes: [...new Uint8Array(bytes!)],
      names: keys.map((key) => key.name),
      list_complete,
      gone: await env.KV.get("text"),
    });
  },

  "/kv/stream": async (_, env) => {
    await env.KV.put("stream", new Response("from a stream").body!);
    return new Response(await env.KV.get("stream", "stream"));
  },

  "/r2": async (_, env) => {
    const put = await env.BUCKET.put("a.txt", "contents", {
      httpMetadata: { contentType: "text/plain" },
      customMetadata: { owner: "me" },
    });
    const object = await env.BUCKET.get("a.txt");
    if (object === null) return new Response("gone", { status: 404 });
    const headers = new Headers();
    object.writeHttpMetadata(headers);
    headers.set("etag", object.httpEtag);
    headers.set("x-owner", object.customMetadata?.owner ?? "");
    headers.set("x-size", `${put.size}`);
    headers.set("x-uploaded", `${object.uploaded instanceof Date}`);
    return new Response(object.body, { headers });
  },

  "/r2/list": async (_, env) => {
    await Promise.all(["b", "c"].map((name) => env.BUCKET.put(`list/${name}`, name.repeat(3))));
    const { objects, truncated } = await env.BUCKET.list({ prefix: "list/" });
    const range = await env.BUCKET.get("list/b", { range: { offset: 1, length: 1 } });
    return Response.json({
      objects: objects.map(({ key, size }) => ({ key, size })),
      truncated,
      range: await range?.text(),
      missing: await env.BUCKET.get("nothing"),
    });
  },

  "/d1": async (_, env) => {
    await env.DB.exec("DROP TABLE IF EXISTS users");
    await env.DB.exec("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score REAL)");
    const insert = env.DB.prepare("INSERT INTO users (name, score) VALUES (?, ?)");
    const inserted = await env.DB.batch([insert.bind("Ada", 9.5), insert.bind("Grace", null)]);
    const { results, success } = await env.DB.prepare("SELECT * FROM users ORDER BY id").all<User>();
    const first = await env.DB.prepare("SELECT name FROM users WHERE id = ?1").bind(2).first<string>("name");
    const total = results.reduce((sum, user) => sum + (user.score ?? 0), 0);
    const failure = await env.DB.prepare("SELECT * FROM nothing").all().catch((error: Error) => error.message);
    return Response.json({ changes: inserted.map((it) => it.meta.changes), results, success, first, total, failure });
  },

  "/queue": async (_, env) => {
    const at = new Date(0);
    await env.QUEUE.send({ text: "first", at, tags: new Map([["a", 1]]) }, { contentType: "v8" });
    await env.QUEUE.sendBatch([{ body: { text: "second", at, tags: new Map([["a", 2]]) }, contentType: "v8" }]);
    return new Response("sent");
  },

  "/history": async (_, env) => new Response(await env.KV.get("history")),

  "/wait-until": (_, env, context) => {
    context.waitUntil(scheduler.wait(5).then(() => history(env, "waited")));
    return new Response("answered first");
  },
};
