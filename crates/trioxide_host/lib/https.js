// node:https. Programs only have the side of it that they use: the client is in
// `internal/https/client`, and the server in `internal/https/server`.

import { provided, required } from 'internal/optional';

const missing = (part, name) =>
  function () {
    return required(part, `https.${name}`);
  };

export const { Agent, get, globalAgent, request } = provided('httpsClient') ?? {
  Agent: missing('httpsClient', 'Agent'),
  get: missing('httpsClient', 'get'),
  globalAgent: undefined,
  request: missing('httpsClient', 'request'),
};

export const { Server, createServer } = provided('httpsServer') ?? {
  Server: missing('httpsServer', 'Server'),
  createServer: missing('httpsServer', 'createServer'),
};

export default {
  Agent,
  Server,
  createServer,
  get,
  get globalAgent() {
    return provided('httpsClient')?.agents.https;
  },
  set globalAgent(agent) {
    required('httpsClient', 'https.globalAgent').agents.https = agent;
  },
  request,
};
