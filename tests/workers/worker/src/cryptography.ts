import type { Route } from "./environment.js";

const hex = (bytes: ArrayBuffer) => [...new Uint8Array(bytes)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
const encode = (text: string) => new TextEncoder().encode(text);

export const cryptography: Record<string, Route> = {
  "/crypto/digest": async (request) => new Response(hex(await crypto.subtle.digest("SHA-256", await request.arrayBuffer()))),

  "/crypto/hmac": async () => {
    const { subtle } = crypto;
    const algorithm = { name: "HMAC", hash: "SHA-256" };
    const key = await subtle.importKey("raw", encode("key"), algorithm, false, ["sign", "verify"]);
    const signature = await subtle.sign("HMAC", key, encode("message"));
    const isValid = await subtle.verify("HMAC", key, signature, encode("message"));
    return Response.json([hex(signature), isValid, key.type, key.extractable, key.usages]);
  },

  "/crypto/random": () => {
    const bytes = new Uint8Array(16);
    const same = crypto.getRandomValues(bytes);
    const id = crypto.randomUUID();
    const isRandom = bytes.some((byte) => byte !== 0) && Math.random() !== Math.random();
    return Response.json([same === bytes, isRandom, /^[0-9a-f-]{36}$/.test(id)]);
  },
};
