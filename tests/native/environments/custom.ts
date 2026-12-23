// The web's globals without `fetch`, and `node:events` and `node:buffer` without the global.
import { Buffer as Bytes } from "node:buffer";
import { EventEmitter, once } from "node:events";

console.log(typeof fetch, typeof process, typeof Buffer, "Buffer" in globalThis);
console.log(Bytes.from("text").toString("hex"));
const emitter = new EventEmitter();
const event = once(emitter, "ready");
emitter.emit("ready", 1);
console.log(await event);
