// node:dns.

import promises from 'dns/promises';
import { CODES } from 'internal/dns/errors';
import {
  ADDRCONFIG,
  ALL,
  V4MAPPED,
  getDefaultResultOrder,
  lookup,
  lookupService,
  setDefaultResultOrder,
} from 'internal/dns/lookup';
import { CallbackResolver as Resolver, setServers, sharedFunctions } from 'internal/dns/resolver';
import { promisify } from 'util';

const functions = sharedFunctions(Resolver);
Object.defineProperty(lookup, promisify.custom, { value: promises.lookup, configurable: true });
Object.defineProperty(lookupService, promisify.custom, { value: promises.lookupService, configurable: true });

const dns = {
  lookup,
  lookupService,
  Resolver,
  getDefaultResultOrder,
  setDefaultResultOrder,
  setServers,
  ADDRCONFIG,
  ALL,
  V4MAPPED,
  ...CODES,
  ...functions,
  promises,
};
export default dns;
export {
  ADDRCONFIG,
  ALL,
  Resolver,
  V4MAPPED,
  getDefaultResultOrder,
  lookup,
  lookupService,
  promises,
  setDefaultResultOrder,
  setServers,
};
export const {
  NODATA,
  FORMERR,
  SERVFAIL,
  NOTFOUND,
  NOTIMP,
  REFUSED,
  BADQUERY,
  BADNAME,
  BADFAMILY,
  BADRESP,
  CONNREFUSED,
  TIMEOUT,
  EOF,
  FILE,
  NOMEM,
  DESTRUCTION,
  BADSTR,
  BADFLAGS,
  NONAME,
  BADHINTS,
  NOTINITIALIZED,
  LOADIPHLPAPI,
  ADDRGETNETWORKPARAMS,
  CANCELLED,
} = CODES;
export const {
  getServers,
  resolve,
  resolve4,
  resolve6,
  resolveAny,
  resolveCaa,
  resolveCname,
  resolveMx,
  resolveNaptr,
  resolveNs,
  resolvePtr,
  resolveSoa,
  resolveSrv,
  resolveTlsa,
  resolveTxt,
  reverse,
} = functions;
