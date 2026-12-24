// The certificates of the authorities that are trusted unless a program says otherwise.

import { provide } from 'internal/optional';
import { toPem } from 'internal/x509';
import { bundled, extra } from 'native:roots';

const list = (certificates) =>
  Object.freeze(certificates.map((it) => toPem(Buffer.from(it.buffer, it.byteOffset, it.byteLength)).trimEnd()));

let own;
let added;
provide('rootCertificates', {
  get bundled() {
    own ??= list(bundled());
    return own;
  },
  extra() {
    added ??= list(extra());
    return added;
  },
});
