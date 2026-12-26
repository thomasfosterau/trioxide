import type { Route } from "./environment.js";

export const bodies: Record<string, Route> = {
  "/json": async (request) => {
    const { name, tags = [] } = await request.json<{ name: string; tags?: string[] }>();
    return Response.json({ name: name.toUpperCase(), count: tags.length });
  },

  "/form": async (request) => {
    const form = await request.formData();
    const found: string[] = [];
    for (const [name, value] of form) {
      found.push(typeof value === "string" ? `${name}=${value}` : `${name}: ${value.name} ${value.type} ${await value.text()}`);
    }
    return Response.json(found);
  },

  "/form/made": () => {
    const form = new FormData();
    form.set("a", "1");
    form.set("b", "2");
    return new Response(new URLSearchParams([...form] as [string, string][]));
  },

  "/bytes": async (request) => {
    const bytes = new Uint8Array(await request.arrayBuffer());
    return new Response(bytes.reverse(), { headers: { "content-type": "application/octet-stream" } });
  },

  "/blob/stored": async (request, env) => {
    const blob = await request.blob();
    const { size } = (await env.BUCKET.put("blob", new Blob(["<", blob.slice(1, 3), ">"])))!;
    return new Response(`${size} ${await (await env.BUCKET.get("blob"))?.text()}`);
  },

  "/blob": async (request) => {
    const blob = await request.blob();
    return new Response(new Blob([blob, "!", new Uint8Array([33])], { type: "text/x-blob" }));
  },
};
