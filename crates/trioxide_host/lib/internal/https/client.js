// The client of `node:https`. It is `node:http`'s, over TLS.

import { Agent as HttpAgent } from 'internal/http/agent';
import { ClientRequest, agents, normalize } from 'internal/http/client';
import { inherit } from 'internal/http/messages';
import { provide } from 'internal/optional';
import { connect } from 'internal/tls/client';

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

function Agent(options) {
  if (!(this instanceof Agent)) return new Agent(options);
  const own = { __proto__: null, ...options };
  own.defaultPort ??= 443;
  own.protocol ??= 'https:';
  HttpAgent.call(this, own);
  this.maxCachedSessions = this.options.maxCachedSessions ?? 100;
  this._sessionCache = { map: {}, list: [] };
}
inherit(Agent, HttpAgent, {
  createConnection(...args) {
    const [first, second, third] = args;
    const own = [first, second, third].find((it) => it !== null && typeof it === 'object');
    const options = own === first ? own : { ...own };
    if (typeof first === 'number') options.port = first;
    if (typeof second === 'string') options.host = second;
    const { _agentKey: key } = options;
    if (!key) return connect(options);
    const session = this._getSession(key);
    const socket = connect(session === undefined ? options : { session, ...options });
    socket.on('session', (it) => this._cacheSession(key, it));
    // A connection that failed may have done so because of its session.
    socket.once('close', (hadError) => hadError && this._evictSession(key));
    return socket;
  },
  _getSession(key) {
    return this._sessionCache.map[key];
  },
  _cacheSession(key, session) {
    if (this.maxCachedSessions === 0) return;
    const { map, list } = this._sessionCache;
    if (map[key] === undefined) {
      if (list.length >= this.maxCachedSessions) delete map[list.shift()];
      list.push(key);
    }
    map[key] = session;
  },
  _evictSession(key) {
    const { map, list } = this._sessionCache;
    const index = list.indexOf(key);
    if (index === -1) return;
    list.splice(index, 1);
    delete map[key];
  },
  getName(options = {}) {
    const name = HttpAgent.prototype.getName.call(this, options);
    return `${name}:${TELLING.map((it) => telling(options, it)).join(':')}`;
  },
});

agents.https = new Agent({ keepAlive: true, scheduling: 'lifo', timeout: 5000 });
const globalAgent = agents.https;

function request(...args) {
  const [options, callback] = normalize(...args);
  options._defaultAgent = agents.https;
  return new ClientRequest(options, callback);
}

function get(url, options, callback) {
  const own = request(url, options, callback);
  own.end();
  return own;
}

provide('httpsClient', { Agent, agents, get, globalAgent, request });
