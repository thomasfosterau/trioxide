// node:dns/promises.

import { CODES } from 'internal/dns/errors';
import {
  getDefaultResultOrder,
  promiseLookup as lookup,
  promiseLookupService as lookupService,
  setDefaultResultOrder,
} from 'internal/dns/lookup';
import { PromiseResolver as Resolver, setServers, sharedFunctions } from 'internal/dns/resolver';

const functions = sharedFunctions(Resolver);
Object.defineProperty(lookup, 'name', { value: 'lookup', configurable: true });
Object.defineProperty(lookupService, 'name', { value: 'lookupService', configurable: true });

export default {
  lookup,
  lookupService,
  Resolver,
  getDefaultResultOrder,
  setDefaultResultOrder,
  setServers,
  ...CODES,
  ...functions,
};
export { Resolver, getDefaultResultOrder, lookup, lookupService, setDefaultResultOrder, setServers };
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
