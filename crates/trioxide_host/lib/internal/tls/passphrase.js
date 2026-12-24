// Encrypted keys for `node:tls`.

import { createPrivateKey } from 'internal/crypto/asymmetric';
import { provide } from 'internal/optional';

provide('passphrase', (key, passphrase) =>
  createPrivateKey({ key, passphrase }).export({ type: 'pkcs8', format: 'pem' }),
);
