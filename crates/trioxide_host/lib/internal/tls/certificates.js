// What the certificates of a connection say, for the programs that ask.

import { codedError } from 'internal/errors';
import { provide, required } from 'internal/optional';
import { held } from 'internal/tls/options';
import { canonicalIp, fromPem, isIssuedBy, read, toLegacy } from 'internal/x509';

/** The certificates in the options that a connection trusts. */
function authorities({ _authorities: own }) {
  if (!own) return [];
  const isText = (it) => typeof it === 'string' || ArrayBuffer.isView(it);
  const list = Array.isArray(own) ? own : [isText(own) ? own : (held(own).ca ?? '')];
  const text = (it) => (typeof it === 'string' ? it : Buffer.from(it.buffer, it.byteOffset, it.byteLength).toString());
  return list.flatMap((it) => fromPem(text(it)));
}

/** The first certificate of a chain (`which` it is in what `_about` returns) as an object, with those
 * of its issuers if it's to be detailed. */
function describe(socket, which, isDetailed) {
  const [first, ...others] = (socket._about()?.[which] ?? []).map(read);
  if (first === undefined) return {};
  const legacy = toLegacy(first);
  if (!isDetailed) return legacy;
  others.push(...authorities(socket).map(read).filter(Boolean));
  for (let [own, shown] = [first, legacy]; ; ) {
    if (isIssuedBy(own, own)) {
      shown.issuerCertificate = shown;
      return legacy;
    }
    const index = others.findIndex((it) => isIssuedBy(own, it));
    if (index === -1) return legacy;
    [own] = others.splice(index, 1);
    shown.issuerCertificate = toLegacy(own);
    shown = shown.issuerCertificate;
  }
}

function create(socket, which) {
  const der = socket._about()?.[which][0];
  if (der === undefined) return undefined;
  const X509Certificate = required('X509Certificate', 'X509Certificate of node:crypto');
  return new X509Certificate(der);
}

const withoutDot = (host) => host.replace(/\.$/, '');
const labels = (host) => withoutDot(host).replace(/[A-Z]/g, (letter) => letter.toLowerCase()).split('.');

/** Whether a name of a certificate, maybe with a `*` in its first label, is a host's. */
function matches(host, pattern) {
  if (!pattern) return false;
  const [own, parts] = [labels(host), labels(pattern)];
  if (own.length !== parts.length || parts.includes('') || parts.some((part) => /[^\u0021-\u007f]/u.test(part))) {
    return false;
  }
  if (own.some((label, index) => index > 0 && label !== parts[index])) return false;
  const [first, start] = [own[0], parts[0]];
  const pieces = start.split('*');
  if (pieces.length === 1 || start.includes('xn--')) return first === start;
  if (pieces.length > 2 || parts.length <= 2) return false;
  const [before, after] = pieces;
  return before.length + after.length <= first.length && first.startsWith(before) && first.endsWith(after);
}

/** The names of a certificate, some of them in quotes as in JSON. */
function alternatives(text) {
  const names = [];
  let rest = text;
  while (rest !== '') {
    const found = /^((?:[^,"]|"(?:[^"\\]|\\.)*")*)(?:, |$)/.exec(rest);
    if (found === null) {
      throw codedError(SyntaxError, 'ERR_TLS_CERT_ALTNAME_FORMAT', 'Invalid subject alternative name string');
    }
    names.push(found[1].replace(/"(?:[^"\\]|\\.)*"/g, (quoted) => JSON.parse(quoted)));
    if (found[0] === rest) break;
    rest = rest.slice(found[0].length);
  }
  return names;
}

/** The error if a certificate, as `getPeerCertificate()` returns it, isn't a host's. */
export function checkServerIdentity(hostname, cert) {
  const { subject, subjectaltname } = cert;
  const host = withoutDot(`${hostname}`);
  const names = subjectaltname ? alternatives(subjectaltname) : [];
  const values = (kind) => names.filter((name) => name.startsWith(kind)).map((name) => name.slice(kind.length));
  const hosts = values('DNS:');
  const bracketed = /^\[(.*:.*)\]$/.exec(host);
  const ip = canonicalIp(bracketed === null ? host : bracketed[1]);
  let reason;
  if (ip !== undefined) {
    const ips = values('IP Address:');
    if (ips.some((it) => canonicalIp(it) === ip)) return undefined;
    reason = `IP: ${host} is not in the cert's list: ${ips.map(shorten).join(', ')}`;
  } else if (hosts.length > 0) {
    if (hosts.some((name) => matches(host, name))) return undefined;
    reason = `Host: ${host}. is not in the cert's altnames: ${subjectaltname}`;
  } else if (subject?.CN) {
    // Only without other names.
    if ([subject.CN].flat().some((name) => matches(host, name))) return undefined;
    reason = `Host: ${host}. is not cert's CN: ${subject.CN}`;
  } else reason = 'Cert does not contain a DNS name';
  const message = `Hostname/IP does not match certificate's altnames: ${reason}`;
  const error = codedError(Error, 'ERR_TLS_CERT_ALTNAME_INVALID', message);
  return Object.assign(error, { reason, host, cert });
}

/** An IP address as it's usually written, with the longest zeros left out. */
function shorten(address) {
  const ip = canonicalIp(address);
  if (ip === undefined || !ip.includes(':')) return ip ?? address;
  const text = ip.toLowerCase();
  const zeros = (text.match(/\b0(?::0)+\b/g) ?? []).reduce((a, b) => (b.length > a.length ? b : a), '');
  if (zeros === '') return text;
  return text.replace(new RegExp(`(^|:)${zeros}(:|$)`), '::');
}

provide('certificates', { checkServerIdentity, create, describe });
