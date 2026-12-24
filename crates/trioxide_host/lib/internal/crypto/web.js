// The globals of Web Crypto (https://w3c.github.io/webcrypto). What `crypto.subtle` does is in
// `internal/crypto/subtle`, for the programs that name it.

import { CryptoKey } from 'internal/crypto/key';
import * as random from 'internal/crypto/random';
import { provided } from 'internal/optional';
import { codedError } from 'internal/errors';
import { defineGlobals, defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { define_global } from 'native:global';

const { SubtleCrypto, subtle } = provided('subtle') ?? {
  SubtleCrypto: class SubtleCrypto {
    constructor() {
      throw illegalConstructor();
    }
  },
};

function check(value) {
  if (value !== crypto) throw invalidThis('Crypto');
}

export class Crypto {
  constructor() {
    throw illegalConstructor();
  }

  get subtle() {
    check(this);
    return subtle;
  }

  getRandomValues(array) {
    check(this);
    if (arguments.length === 0) {
      const message = "Failed to execute 'getRandomValues' on 'Crypto': 1 argument required, but only 0 present.";
      throw codedError(TypeError, 'ERR_MISSING_ARGS', message);
    }
    return random.getRandomValues(array);
  }

  randomUUID() {
    check(this);
    return random.randomUUID();
  }
}
defineInterface(Crypto, ['subtle', 'getRandomValues', 'randomUUID']);

export const crypto = Object.create(Crypto.prototype);

defineGlobals({ Crypto, CryptoKey, SubtleCrypto });
define_global('crypto', crypto, true);
