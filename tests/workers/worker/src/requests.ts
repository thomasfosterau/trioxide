import type { Route } from "./environment.js";

const COUNTER = { visits: 0 };

export const requests: Record<string, Route> = {
  "/text": (_, env) => new Response(`Hello ${env.NAME}`),

  "/request": async (request) => {
    const url = new URL(request.url);
    return Response.json({
      method: request.method,
      path: url.pathname,
      query: [...url.searchParams],
      header: request.headers.get("X-Test"),
      missing: request.headers.get("x-missing"),
      type: request.headers.get("content-type"),
      body: request.body === null ? null : await request.text(),
      used: request.bodyUsed,
      redirect: request.redirect,
      isRequest: request instanceof Request,
      cf: typeof request.cf,
    });
  },

  "/response": () => {
    const headers = new Headers({ "x-one": "1", "Content-Type": "text/x-own" });
    headers.append("x-many", "a");
    headers.append("x-many", "b");
    headers.append("set-cookie", "a=1; Path=/");
    headers.append("set-cookie", "b=2");
    return new Response("made", { status: 201, statusText: "Made", headers });
  },

  "/empty": () => new Response(null, { status: 204 }),
  "/redirect": () => Response.redirect("https://example.com/there", 307),
  "/visits": () => new Response(String(++COUNTER.visits)),

  "/clone": async (request) => {
    const copy = request.clone();
    const changed = new Request(request, { headers: { "x-test": "changed" } });
    return Response.json([await copy.text(), changed.headers.get("x-test"), await changed.text()]);
  },

  "/fetch": async () => {
    const response = await fetch("https://upstream.example/echo?q=1", {
      method: "POST",
      body: JSON.stringify({ a: 1 }),
      headers: { "content-type": "application/json", "x-test": "yes" },
    });
    return Response.json({
      status: response.status,
      ok: response.ok,
      url: response.url,
      type: response.headers.get("content-type"),
      body: await response.json(),
    });
  },

  "/fetch/pass": async (request) => {
    const url = new URL(request.url);
    url.host = "upstream.example";
    url.pathname = "/pass";
    const response = await fetch(new Request(url, request));
    const own = new Response(response.body, response);
    own.headers.set("x-passed", "true");
    return own;
  },

  "/service": async (_, env) => {
    const response = await env.OTHER.fetch("https://other/path", { headers: { "x-test": "service" } });
    return new Response(`other said: ${await response.text()}`, response);
  },
};
