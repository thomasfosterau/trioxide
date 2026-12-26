// The HTTP server around what Next.js built. The adapter copies it to `build/`.

const { createServer } = require("node:http");
const { createReadStream } = require("node:fs");
const { extname } = require("node:path");
const Module = require("node:module");
const manifests = require("./manifests.cjs");

// All the code Next.js compiles while it runs is that of its manifests.
const vm = {
  compileFunction(source, _parameters, { filename }) {
    const own = manifests[filename.slice(filename.lastIndexOf("/") + 1) + source];
    if (!own) throw new Error(`${filename} isn't part of the program`);
    return own;
  },
};
const load = Module._load;
Module._load = function (request, ...rest) {
  return request === "vm" ? vm : load.call(this, request, ...rest);
};

const TYPES = { ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8" };

exports.serve = ({ files, dynamic, pages }) => {
  const patterns = dynamic.map(({ pattern, page }) => ({ pattern: new RegExp(pattern), page }));

  function find(pathname) {
    if (Object.hasOwn(pages, pathname) && !pathname.startsWith("/_")) return pages[pathname];
    const match = patterns.find(({ pattern }) => pattern.test(pathname));
    return pages[match ? match.page : "/_not-found"];
  }

  const server = createServer((request, response) => {
    const [pathname, ...query] = request.url.split("?");
    if (Object.hasOwn(files, pathname)) {
      response.setHeader("cache-control", "public,max-age=31536000,immutable");
      response.setHeader("content-type", TYPES[extname(pathname)] ?? "application/octet-stream");
      createReadStream(files[pathname]).pipe(response);
      return;
    }
    if (pathname !== "/" && pathname.endsWith("/")) {
      response.writeHead(308, { location: [pathname.replace(/\/+$/, ""), ...query].join("?") }).end();
      return;
    }
    find(pathname)()
      .handler(request, response, { waitUntil() {}, requestMeta: { relativeProjectDir: "." } })
      .catch((error) => {
        console.error(error);
        if (!response.headersSent) response.statusCode = 500;
        response.end();
      });
  });
  server.listen(Number(process.env.PORT ?? 3000), process.env.HOST ?? "0.0.0.0", () => {
    console.log(`listening on ${server.address().port}`);
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
};
