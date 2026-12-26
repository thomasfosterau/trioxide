import { bindings, consume, history } from "./bindings.js";
import { bodies } from "./bodies.js";
import { cryptography } from "./cryptography.js";
import type { Env, Message, Route } from "./environment.js";
import { node } from "./node.js";
import { objects } from "./objects.js";
import { requests } from "./requests.js";
import { runtime } from "./runtime.js";
import { sockets } from "./sockets.js";
import { streams } from "./streams.js";

const routes: Record<string, Route> = {
  ...bindings,
  ...bodies,
  ...cryptography,
  ...node,
  ...objects,
  ...requests,
  ...runtime,
  ...sockets,
  ...streams,
};

export { Accounts, Counter } from "./objects.js";
export { Room } from "./sockets.js";

class HttpError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

export default {
  async fetch(request, env, context): Promise<Response> {
    const { pathname } = new URL(request.url);
    try {
      const route = routes[pathname];
      if (route === undefined) throw new HttpError(404, `no ${pathname}`);
      return await route(request, env, context);
    } catch (error) {
      if (error instanceof HttpError) return new Response(error.message, { status: error.status });
      if (pathname.startsWith("/uncaught")) throw error;
      return new Response(String(error), { status: 500 });
    }
  },

  async queue(batch, env) {
    await consume(batch, env);
  },

  async scheduled(controller, env, context) {
    context.waitUntil(history(env, `scheduled ${controller.cron} ${controller.scheduledTime}`));
  },
} satisfies ExportedHandler<Env, Message>;
