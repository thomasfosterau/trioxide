// The errors of `node:http2`.

import { codedError, invalidArgumentType } from 'internal/errors';

/** Makes what throws an error that needs nothing said about it. */
const plain = (Base, code, message) => () => codedError(Base, `ERR_HTTP2_${code}`, message);
const told = (Base, code, describe) => (value) => codedError(Base, `ERR_HTTP2_${code}`, describe(value));

export const alternativeOrigin = plain(TypeError, 'ALTSVC_INVALID_ORIGIN', 'HTTP/2 ALTSVC frames require a valid origin');
export const alternativeLength = plain(TypeError, 'ALTSVC_LENGTH', 'HTTP/2 ALTSVC frames are limited to 16382 bytes');
export const connectAuthority = plain(
  Error, 'CONNECT_AUTHORITY', ':authority header is required for CONNECT requests',
);
export const connectPath = plain(Error, 'CONNECT_PATH', 'The :path header is forbidden for CONNECT requests');
export const connectScheme = plain(Error, 'CONNECT_SCHEME', 'The :scheme header is forbidden for CONNECT requests');
export const wentAway = plain(Error, 'GOAWAY_SESSION', 'New streams cannot be created after receiving a GOAWAY');
export const headersAfterRespond = plain(
  Error, 'HEADERS_AFTER_RESPOND', 'Cannot specify additional headers after response initiated',
);
export const headersSent = plain(Error, 'HEADERS_SENT', 'Response has already been initiated.');
export const singleValue = told(
  TypeError, 'HEADER_SINGLE_VALUE', (name) => `Header field "${name}" must only have a single value`,
);
export const infoStatus = plain(RangeError, 'INFO_STATUS_NOT_ALLOWED', 'Informational status codes cannot be used');
export const connectionHeader = told(
  TypeError,
  'INVALID_CONNECTION_HEADERS',
  (name) => `HTTP/1 Connection specific headers are forbidden: "${name}"`,
);
export const invalidHeaderValue = (value, name) =>
  codedError(TypeError, 'ERR_HTTP2_INVALID_HEADER_VALUE', `Invalid value "${value}" for header "${name}"`);
export const invalidInfoStatus = told(
  RangeError, 'INVALID_INFO_STATUS', (status) => `Invalid informational status code: ${status}`,
);
export const invalidOrigin = plain(TypeError, 'INVALID_ORIGIN', 'HTTP/2 ORIGIN frames require a valid origin');
export const packedLength = plain(
  RangeError, 'INVALID_PACKED_SETTINGS_LENGTH', 'Packed settings length must be a multiple of six',
);
export const pseudoHeader = told(
  TypeError, 'INVALID_PSEUDOHEADER', (name) => `"${name}" is an invalid pseudoheader or is used incorrectly`,
);
export const invalidSession = plain(Error, 'INVALID_SESSION', 'The session has been destroyed');
export const invalidStream = plain(Error, 'INVALID_STREAM', 'The stream has been destroyed');
export const tooManySettings = plain(
  Error, 'MAX_PENDING_SETTINGS_ACK', 'Maximum number of pending settings acknowledgements',
);
export const nestedPush = plain(Error, 'NESTED_PUSH', 'A push stream cannot initiate another push stream.');
export const socketManipulation = plain(
  Error, 'NO_SOCKET_MANIPULATION', 'HTTP/2 sockets should not be directly manipulated (e.g. read and written)',
);
export const originLength = plain(TypeError, 'ORIGIN_LENGTH', 'HTTP/2 ORIGIN frames are limited to 16382 bytes');
export const outOfStreams = plain(
  Error, 'OUT_OF_STREAMS', 'No stream ID is available because maximum stream ID has been reached',
);
export const payloadForbidden = told(
  Error, 'PAYLOAD_FORBIDDEN', (status) => `Responses with ${status} status must not have a payload`,
);
export const pingCancelled = plain(Error, 'PING_CANCEL', 'HTTP2 ping cancelled');
export const pingLength = plain(RangeError, 'PING_LENGTH', 'HTTP2 ping payload must be 8 bytes');
export const noPseudoHeaders = plain(TypeError, 'PSEUDOHEADER_NOT_ALLOWED', 'Cannot set HTTP/2 pseudo-headers');
export const pushDisabled = plain(Error, 'PUSH_DISABLED', 'HTTP/2 client has disabled push streams');
export const sendDirectory = plain(Error, 'SEND_FILE', 'Directories cannot be sent');
export const sendUnseekable = plain(
  Error, 'SEND_FILE_NOSEEK', 'Offset or length can only be specified for regular files',
);
export const sessionError = told(Error, 'SESSION_ERROR', (code) => `Session closed with error code ${code}`);
export const socketBound = plain(Error, 'SOCKET_BOUND', 'The socket is already bound to an Http2Session');
export const socketUnbound = plain(
  Error, 'SOCKET_UNBOUND', 'The socket has been disconnected from the Http2Session',
);
export const switchingProtocols = plain(
  Error, 'STATUS_101', 'HTTP status code 101 (Switching Protocols) is forbidden in HTTP/2',
);
export const invalidStatus = told(RangeError, 'STATUS_INVALID', (status) => `Invalid status code: ${status}`);
export const streamError = told(Error, 'STREAM_ERROR', (code) => `Stream closed with error code ${code}`);
export const tooManyCustomSettings = plain(
  Error, 'TOO_MANY_CUSTOM_SETTINGS', 'Number of custom settings exceeds MAX_ADDITIONAL_SETTINGS',
);
export const tooManyOrigins = told(
  Error, 'TOO_MANY_ORIGINS', (most) => `The server sent more ORIGIN frames than the allowed number of ${most}`,
);
export const trailersSent = plain(Error, 'TRAILERS_ALREADY_SENT', 'Trailing headers have already been sent');
export const trailersNotReady = plain(
  Error, 'TRAILERS_NOT_READY', 'Trailing headers cannot be sent until after the wantTrailers event is emitted',
);
export const unsupportedProtocol = told(
  Error, 'UNSUPPORTED_PROTOCOL', (protocol) => `protocol "${protocol}" is unsupported.`,
);

/** A stream that never got to be, because of its session. */
export function streamCancelled(cause) {
  const error = codedError(Error, 'ERR_HTTP2_STREAM_CANCEL', 'The pending stream has been canceled');
  if (cause) {
    error.message += ` (caused by: ${cause.message})`;
    error.cause = cause;
  }
  return error;
}

export function invalidSetting(name, actual, least, most) {
  const Base = least === undefined ? TypeError : RangeError;
  const message = `Invalid value for setting "${name}": ${actual}`;
  const error = codedError(Base, 'ERR_HTTP2_INVALID_SETTING_VALUE', message);
  error.actual = actual;
  if (least !== undefined) {
    error.min = least;
    error.max = most;
  }
  return error;
}

/** What is wrong by its number in the protocol, in nghttp2's words. */
const FAULTS = {
  __proto__: null,
  '-501': 'Invalid argument',
  '-505': 'Protocol error',
  '-509': 'No more Stream ID available',
  '-510': 'Stream was already closed or invalid',
  '-511': 'Stream is closing',
  '-512': 'The transmission is not allowed for this stream',
  '-513': 'Stream ID is invalid',
  '-514': 'Invalid stream state',
  '-516': 'request HEADERS is not allowed',
  '-517': 'GOAWAY has already been sent',
  '-518': 'Invalid header block',
  '-519': 'Invalid state',
  '-522': 'The length of the frame is invalid',
  '-523': 'Header compression/decompression error',
  '-524': 'Flow control error',
  '-528': 'Server push is disabled by peer',
  '-529': 'DATA or HEADERS frame has already been submitted for the stream',
  '-530': 'The current session is closing',
  '-531': 'Invalid HTTP header field was received',
  '-532': 'Violation in HTTP messaging rule',
  '-533': 'Stream was refused',
  '-534': 'Internal error',
  '-535': 'Cancel',
  '-536': 'When a local endpoint expects to receive SETTINGS frame, it receives an other type of frame',
  '-537': 'SETTINGS frame contained more than the maximum allowed entries',
  '-902': 'The user callback function failed',
  '-903': 'Received bad client magic byte string',
  '-904': 'Flooding was detected in this HTTP/2 session, and it must be closed',
  '-905': 'Too many CONTINUATION frames following a HEADER frame',
};

export const TOO_MANY_INVALID_FRAMES = 'ERR_HTTP2_TOO_MANY_INVALID_FRAMES';

/** An error of the protocol, by its number and perhaps by a code of Node's. */
export class NghttpError extends Error {
  constructor(fault, code) {
    super(code === TOO_MANY_INVALID_FRAMES ? 'Too many invalid HTTP/2 frames' : (FAULTS[fault] ?? 'Unknown error code'));
    this.code = code ?? 'ERR_HTTP2_ERROR';
    this.errno = fault;
  }

  toString() {
    return `${this.name} [${this.code}]: ${this.message}`;
  }
}

/** Checks something that may be left out. */
export function checkOptionalObject(value, name, expected = 'of type object') {
  if (value !== undefined && (value === null || typeof value !== 'object' || Array.isArray(value))) {
    throw invalidArgumentType(name, expected, value);
  }
}

export function checkOptionalArray(value, name) {
  if (value !== undefined && !Array.isArray(value)) throw invalidArgumentType(name, 'an instance of Array', value);
}
