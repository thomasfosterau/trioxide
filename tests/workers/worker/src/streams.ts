import type { Route } from "./environment.js";

const encoder = new TextEncoder();

export const streams: Record<string, Route> = {
  "/stream": () => {
    let count = 0;
    const stream = new ReadableStream<Uint8Array>({
      async pull(controller) {
        await scheduler.wait(1);
        controller.enqueue(encoder.encode(`part ${++count}\n`));
        if (count === 3) controller.close();
      },
    });
    return new Response(stream);
  },

  "/stream/pass": (request) => new Response(request.body),

  "/stream/upper": (request) => {
    const upper = new TransformStream<string, string>({
      transform: (chunk, controller) => controller.enqueue(chunk.toUpperCase()),
    });
    const body = request.body!
      .pipeThrough(new TextDecoderStream())
      .pipeThrough(upper)
      .pipeThrough(new TextEncoderStream());
    return new Response(body);
  },

  "/stream/later": (_, __, context) => {
    const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
    const write = async () => {
      const writer = writable.getWriter();
      for (const word of ["one", "two", "three"]) await writer.write(encoder.encode(`${word} `));
      await writer.close();
    };
    context.waitUntil(write());
    return new Response(readable);
  },

  "/stream/tee": async (request) => {
    const [one, two] = request.body!.tee();
    return Response.json([await new Response(one).text(), await new Response(two).text()]);
  },

  "/rewriter": () => {
    const page = new Response("<title>Old</title><a href='/x'>link</a><p>text</p>", {
      headers: { "content-type": "text/html" },
    });
    let seen = 0;
    return new HTMLRewriter()
      .on("title", { element: (element) => void element.setInnerContent("New") })
      .on("a", {
        element(element) {
          seen++;
          element.setAttribute("href", `https://example.com${element.getAttribute("href")}`);
        },
      })
      .on("p", {
        async element(element) {
          await scheduler.wait(1);
          element.after(`<b>${seen}</b>`, { html: true });
        },
      })
      .transform(page);
  },
};
