// The errors of `node:dns`.

import { codedError, invalidArgumentType } from 'internal/errors';

export const CODES = {
  NODATA: 'ENODATA',
  FORMERR: 'EFORMERR',
  SERVFAIL: 'ESERVFAIL',
  NOTFOUND: 'ENOTFOUND',
  NOTIMP: 'ENOTIMP',
  REFUSED: 'EREFUSED',
  BADQUERY: 'EBADQUERY',
  BADNAME: 'EBADNAME',
  BADFAMILY: 'EBADFAMILY',
  BADRESP: 'EBADRESP',
  CONNREFUSED: 'ECONNREFUSED',
  TIMEOUT: 'ETIMEOUT',
  EOF: 'EOF',
  FILE: 'EFILE',
  NOMEM: 'ENOMEM',
  DESTRUCTION: 'EDESTRUCTION',
  BADSTR: 'EBADSTR',
  BADFLAGS: 'EBADFLAGS',
  NONAME: 'ENONAME',
  BADHINTS: 'EBADHINTS',
  NOTINITIALIZED: 'ENOTINITIALIZED',
  LOADIPHLPAPI: 'ELOADIPHLPAPI',
  ADDRGETNETWORKPARAMS: 'EADDRGETNETWORKPARAMS',
  CANCELLED: 'ECANCELLED',
};

/** What a call to a resolver ended with. */
export function lookupError(code, errno, syscall, hostname) {
  const error = new Error(`${syscall} ${code}${hostname ? ` ${hostname}` : ''}`);
  Object.assign(error, { errno, code, syscall });
  if (hostname) error.hostname = hostname;
  return error;
}

export function checkOneOf(value, name, allowed) {
  if (allowed.includes(value)) return;
  const list = allowed.map((own) => (typeof own === 'string' ? `'${own}'` : String(own))).join(', ');
  throw invalidValue(name, value, `must be one of: ${list}`);
}

function invalidValue(name, value, reason) {
  const shown = typeof value === 'string' ? `'${value}'` : String(value);
  const kind = name.includes('.') ? 'property' : 'argument';
  return codedError(TypeError, 'ERR_INVALID_ARG_VALUE', `The ${kind} '${name}' ${reason}. Received ${shown}`);
}

export function checkName(value, name) {
  if (typeof value !== 'string') throw invalidArgumentType(name, 'of type string', value);
  if (value.includes('\0')) throw invalidValue(name, value, 'must be a string without null bytes');
}
