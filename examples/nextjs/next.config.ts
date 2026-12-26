import type { NextConfig } from "next";

const config: NextConfig = {
  poweredByHeader: false,
  adapterPath: require.resolve("./adapter.js"),
};

export default config;
