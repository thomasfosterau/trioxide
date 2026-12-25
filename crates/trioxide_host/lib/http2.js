// node:http2. The protocol is in Rust, in `trioxide_host::http2`. `connect`, the servers with TLS and
// the responses that are files are parts that programs have if they name them.

import { Http2ServerRequest, Http2ServerResponse } from 'internal/http2/compat';
import { constants } from 'internal/http2/constants';
import { kSensitiveHeaders as sensitiveHeaders } from 'internal/http2/headers';
import { createServer, performServerHandshake } from 'internal/http2/server';
import { getDefaultSettings, getPackedSettings, getUnpackedSettings } from 'internal/http2/settings';
import { provided, required } from 'internal/optional';

const connect = provided('http2Client')?.connect ?? (() => required('http2Client', 'http2.connect'));
const createSecureServer =
  provided('http2SecureServer')?.createSecureServer
  ?? (() => required('http2SecureServer', 'http2.createSecureServer'));

export {
  Http2ServerRequest,
  Http2ServerResponse,
  connect,
  constants,
  createSecureServer,
  createServer,
  getDefaultSettings,
  getPackedSettings,
  getUnpackedSettings,
  performServerHandshake,
  sensitiveHeaders,
};
export default {
  connect,
  constants,
  createServer,
  createSecureServer,
  getDefaultSettings,
  getPackedSettings,
  getUnpackedSettings,
  performServerHandshake,
  sensitiveHeaders,
  Http2ServerRequest,
  Http2ServerResponse,
};
