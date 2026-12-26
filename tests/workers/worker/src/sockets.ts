import { DurableObject } from "cloudflare:workers";
import type { Env, Route } from "./environment.js";

/** Clients that hear of each other, also after the object was asleep. */
export class Room extends DurableObject<Env> {
  /** The names of clients that came since the object woke up. */
  #names = new Map<WebSocket, string>();

  constructor(context: DurableObjectState, env: Env) {
    super(context, env);
    context.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  override fetch(request: Request): Response {
    const name = new URL(request.url).searchParams.get("name") ?? "";
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, [name]);
    server.serializeAttachment({ name, joined: [1, 2] });
    this.#names.set(server, name);
    return new Response(null, { status: 101, webSocket: client });
  }

  override webSocketMessage(socket: WebSocket, message: string | ArrayBuffer): void {
    const { name, joined } = socket.deserializeAttachment();
    const text = typeof message === "string" ? message : `${message.byteLength} bytes`;
    const line = [name, this.#names.get(socket), ...this.ctx.getTags(socket), joined.length, text].join(" ");
    for (const other of this.ctx.getWebSockets()) other.send(line);
  }

  override webSocketClose(socket: WebSocket, code: number, reason: string, wasClean: boolean): void {
    for (const other of this.ctx.getWebSockets()) {
      if (other !== socket) other.send(`left ${code} ${reason} ${wasClean}`);
    }
  }
}

export const sockets: Record<string, Route> = {
  "/socket": (request) => {
    if (request.headers.get("Upgrade") !== "websocket") return new Response("not a socket", { status: 426 });
    const [client, server] = Object.values(new WebSocketPair()) as [WebSocket, WebSocket];
    server.accept();
    server.addEventListener("message", (event) => {
      const data: string | ArrayBuffer = event.data;
      if (typeof data === "string") server.send(`${data} ${event.type} ${event.target === server}`);
      else server.send(new Uint8Array(data).reverse());
      if (data === "bye") server.close(4001, "bye too");
    });
    return new Response(null, { status: 101, webSocket: client, headers: { "x-socket": "yes" } });
  },

  "/socket/room": (request, env) => env.ROOM.get(env.ROOM.idFromName("room")).fetch(request),

  /** The Worker as the client. */
  "/socket/client": async (_, env) => {
    const room = env.ROOM.get(env.ROOM.idFromName("client"));
    const { webSocket, status } = await room.fetch("https://room/?name=worker", { headers: { Upgrade: "websocket" } });
    if (webSocket === null) return new Response("no socket");
    const answer = new Promise((resolve) => webSocket.addEventListener("message", (event) => resolve(event.data)));
    webSocket.accept();
    webSocket.send("hello");
    const line = await answer;
    webSocket.close(1000, "done");
    return Response.json([status, line, webSocket instanceof WebSocket, webSocket.readyState === WebSocket.CLOSING]);
  },

  "/socket/status": () => new Response(null, { status: 101 }),

  "/stream/fixed": () => {
    const { readable, writable } = new FixedLengthStream(5);
    const writer = writable.getWriter();
    void writer.write(new TextEncoder().encode("fixed")).then(() => writer.close());
    return new Response(readable);
  },

  "/stream/identity": (request) => new Response(request.body!.pipeThrough(new IdentityTransformStream())),
};
