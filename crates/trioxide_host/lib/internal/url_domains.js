// The functions of `node:url` for the names of hosts.

import { provide } from 'internal/optional';
import { toUnicode } from 'punycode';
import { parse } from 'native:url';

const domainToASCII = (domain) => parse(`ws://${domain}`)?.[6] ?? '';
const domainToUnicode = (domain) => toUnicode(domainToASCII(domain));

provide('url/domains', { domainToASCII, domainToUnicode });
