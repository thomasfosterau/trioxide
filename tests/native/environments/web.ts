// Only what web-interoperable runtimes share. The library's own modules use much more
// (`process.nextTick`, `setImmediate`, `Buffer`), and still have to work.
const seen = (name: string) => typeof (globalThis as Record<string, unknown>)[name];
const missing = ["process", "Buffer", "setImmediate", "clearImmediate"];
console.log(missing.map((name) => `${name}: ${seen(name)}, ${name in globalThis}`).join("\n"));
console.log(typeof process, typeof Buffer);
try {
  process.exit(1);
} catch (error) {
  console.log(String(error));
}

console.log(new URL("../b?c=d", "https://example.com/a/").href);
const blob = new Blob(["some ", "text"]);
console.log(await blob.text());
const squeezed = blob.stream().pipeThrough(new CompressionStream("gzip"));
console.log(await new Response(squeezed.pipeThrough(new DecompressionStream("gzip"))).text());
console.log(await fetch("data:text/plain,hello").then((response) => response.text(), (error) => error.name));
const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc"));
console.log(new Uint8Array(digest).slice(0, 4).join(), crypto.randomUUID().length);

// What defines a global can bring others along, which aren't there either.
console.log(performance instanceof Performance, performance.mark("a").name, "PerformanceMark" in globalThis);

// What a callback of the library is given is the program's global object too.
new Headers({ a: "b" }).forEach(function (this: unknown) {
  console.log(this === globalThis);
});
new FormData().append("a", "b");
await new Promise((resolve) => setTimeout(resolve, 1));

(globalThis as Record<string, unknown>).process = { exitCode: 3 };
console.log(process.exitCode);
