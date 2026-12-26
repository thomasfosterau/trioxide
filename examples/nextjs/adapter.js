// A Next.js adapter whose output is one server that says which files it has: `build/index.cjs`
// requires everything Next.js otherwise finds by names it computes, so that a compiler sees it.

import { mkdirSync, readFileSync, rmSync, writeFileSync, copyFileSync } from "node:fs";
import { basename, extname, join, relative } from "node:path";

const quote = JSON.stringify;

/** @type {import('next').NextAdapter} */
export default {
  name: "one-server",

  onBuildComplete({ outputs, routing, projectDir, distDir }) {
    const out = join(projectDir, "build");
    rmSync(out, { recursive: true, force: true });
    mkdirSync(out);
    const fromOut = (path) => `./${relative(out, path)}`.replace(/^\.\/\.\.\//, "../");

    const routes = [...outputs.appPages, ...outputs.appRoutes].filter(
      ({ pathname }) => !pathname.endsWith(".rsc"),
    );
    const chunks = new Set();
    const manifests = new Set();
    for (const { assets } of routes) {
      for (const path of Object.values(assets)) {
        if (extname(path) !== ".js" || !path.startsWith(`${distDir}/server/`)) continue;
        if (!path.endsWith("-manifest.js")) chunks.add(path);
        else if (path.endsWith("_client-reference-manifest.js")) manifests.add(path);
      }
    }

    // Next.js runs these with `vm.compileFunction`. Here they are functions of the program.
    const functions = [...manifests].map(
      (path) =>
        `${quote(basename(path) + readFileSync(path, "utf8"))}: function (globalThis, process) {\n${readFileSync(path, "utf8")}\n},`,
    );
    writeFileSync(join(out, "manifests.cjs"), `module.exports = {\n${functions.join("\n")}\n};\n`);

    const files = Object.fromEntries(
      outputs.staticFiles
        .filter(({ pathname }) => pathname.startsWith("/_next/"))
        .map(({ pathname, filePath }) => [pathname, relative(projectDir, filePath)]),
    );
    const dynamic = routing.dynamicRoutes.map(({ sourceRegex, destination }) => ({
      pattern: sourceRegex,
      page: destination.replace(/(\$2)?\?.*$/, ""),
    }));
    writeFileSync(
      join(out, "index.cjs"),
      `process.env.NODE_ENV = "production";
require("next/dist/build/adapter/setup-node-env.external");
const { serve } = require("./server.cjs");
// Not called: these are the files that others require by names they compute.
function found() {
${[...chunks].map((path) => `  require(${quote(fromOut(path))});`).join("\n")}
}
serve({
  files: ${quote(files)},
  dynamic: ${quote(dynamic)},
  pages: {
${routes.map(({ pathname, filePath }) => `    ${quote(pathname)}: () => require(${quote(fromOut(filePath))}),`).join("\n")}
  },
});
`,
    );
    copyFileSync(join(projectDir, "server.cjs"), join(out, "server.cjs"));
  },
};
