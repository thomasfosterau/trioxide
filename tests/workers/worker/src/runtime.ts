import type { Route } from "./environment.js";

function depth(level: number): number {
  return depth(level + 1) + 1;
}

export const runtime: Record<string, Route> = {
  "/timers": async () => {
    const order: string[] = [];
    const wait = (delay: number, name: string) =>
      new Promise<void>((resolve) => {
        setTimeout(() => {
          order.push(name);
          resolve();
        }, delay);
      });
    const cancelled = setTimeout(() => order.push("never"), 1);
    clearTimeout(cancelled);
    queueMicrotask(() => order.push("microtask"));
    await Promise.all([wait(20, "late"), wait(1, "early"), Promise.resolve().then(() => order.push("promise"))]);
    let ticks = 0;
    await new Promise<void>((resolve) => {
      const interval = setInterval(() => {
        if (++ticks < 3) return;
        clearInterval(interval);
        resolve();
      }, 1);
    });
    return Response.json({ order, ticks });
  },

  "/environment": (_, env) =>
    Response.json({
      settings: env.SETTINGS,
      hosts: env.SETTINGS.hosts.length,
      has: "KV" in env,
      keys: Object.keys(env).sort(),
      agent: navigator.userAgent,
    }),

  "/date": () => {
    const date = new Date(Date.UTC(2026, 0, 2, 3, 4, 5));
    return Response.json([date, new Intl.DateTimeFormat("en-US", { timeZone: "UTC" }).format(date), date.getTimezoneOffset()]);
  },

  "/now": () => {
    const { Temporal } = globalThis as unknown as { Temporal: any };
    const age = Date.now() - Temporal.Now.instant().epochMilliseconds;
    return Response.json([Math.abs(age) < 1000, Temporal.Now.timeZoneId()]);
  },

  "/deep": () => {
    try {
      return new Response(String(depth(0)));
    } catch (error) {
      return new Response(`${error instanceof RangeError}`);
    }
  },

  "/error": () => {
    throw new TypeError("on purpose");
  },

  "/uncaught": () => {
    throw new TypeError("not caught");
  },

  "/abort": async () => {
    const controller = new AbortController();
    const fetched = fetch("https://upstream.example/slow", { signal: controller.signal });
    controller.abort();
    const reason = await fetched.then(() => "answered", (error: Error) => error.name);
    return Response.json([reason, controller.signal.aborted]);
  },

  "/cache": async (request) => {
    const cache = caches.default;
    const key = new Request("https://cache.example/key");
    const before = await cache.match(key);
    await cache.put(key, new Response("cached", { headers: { "cache-control": "max-age=60" } }));
    const after = await cache.match(key);
    return Response.json([before === undefined, await after?.text(), await cache.delete(key), request.method]);
  },
};
