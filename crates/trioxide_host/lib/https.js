// node:https: the client. It is `node:http`'s, over TLS.

import { Agent as HttpAgent } from 'internal/http/agent';
import { ClientRequest, agents, normalize } from 'internal/http/client';
import { inherit } from 'internal/http/messages';
import { connect } from 'internal/tls/socket';

/** The options that tell connections apart, in Node's order. */
const TELLING = [
  'ca', 'cert', 'clientCertEngine', 'ciphers', 'key', 'pfx', 'rejectUnauthorized', 'servername', 'minVersion',
  'maxVersion', 'secureProtocol', 'crl', 'honorCipherOrder', 'ecdhCurve', 'dhparam', 'secureOptions',
  'sessionIdContext', 'sigalgs', 'privateKeyIdentifier', 'privateKeyEngine', 'secureContext',
  'allowPartialTrustChain', 'ALPNProtocols', 'certificateCompression', 'minDHSize', 'pskCallback', 'requestOCSP',
  'session',
];
/** Those that can be more than a word, so that they are written with their length. */
const LONG = ['ca', 'cert', 'key', 'pfx', 'crl', ...TELLING.slice(-8)];

function describe(value) {
  if (Array.isArray(value)) {
    const items = value.map(describe).map((it) => `${it.length}:${it}`);
    return `a${items.length}:${items.join(':')}`;
  }
  if (ArrayBuffer.isView(value)) {
    const { buffer, byteOffset, byteLength } = value;
    return `v${byteLength}:${Buffer.from(buffer, byteOffset, byteLength).toString('base64')}`;
  }
  const text = String(value);
  return `${(typeof value)[0]}${text.length}:${text}`;
}

function telling(options, name) {
  const value = options[name];
  if (value === undefined || value === null || value === '') return '';
  if (name === 'servername' && value === options.host) return '';
  if (name === 'sigalgs') return JSON.stringify(value);
  if (!LONG.includes(name)) return value;
  // A passphrase would follow the key.
  return name === 'key' ? `${describe(value)}:` : describe(value);
}

export function Agent(options) {
  if (!(this instanceof Agent)) return new Agent(options);
  const own = { __proto__: null, ...options };
  own.defaultPort ??= 443;
  own.protocol ??= 'https:';
  HttpAgent.call(this, own);
  this.maxCachedSessions = this.options.maxCachedSessions ?? 100;
}
inherit(Agent, HttpAgent, {
  createConnection(...args) {
    const [first, second, third] = args;
    const own = [first, second, third].find((it) => it !== null && typeof it === 'object');
    const options = own === first ? own : { ...own };
    if (typeof first === 'number') options.port = first;
    if (typeof second === 'string') options.host = second;
    return connect(options);
  },
  getName(options = {}) {
    const name = HttpAgent.prototype.getName.call(this, options);
    return `${name}:${TELLING.map((it) => telling(options, it)).join(':')}`;
  },
});

agents.https = new Agent({ keepAlive: true, scheduling: 'lifo', timeout: 5000 });
export const globalAgent = agents.https;

export function request(...args) {
  const [options, callback] = normalize(...args);
  options._defaultAgent = agents.https;
  return new ClientRequest(options, callback);
}

export function get(url, options, callback) {
  const own = request(url, options, callback);
  own.end();
  return own;
}

export default {
  Agent,
  get,
  get globalAgent() {
    return agents.https;
  },
  set globalAgent(agent) {
    agents.https = agent;
  },
  request,
};
