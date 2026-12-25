// What the algorithms of `crypto.subtle` share.

export const failure = (message, name) => new DOMException(message, name);

export const FAILED = 'The operation failed for an operation-specific reason';

/** What a native function calls back with, which is nothing or the reason if it fails. */
export function job(start) {
  return new Promise((resolve, reject) => {
    start((result) => {
      if (result !== undefined && typeof result !== 'string') resolve(result);
      else reject(failure(FAILED, 'OperationError'));
    });
  });
}

export function checkUsages(usages, allowed, message) {
  if (usages.some((usage) => !allowed.includes(usage))) throw failure(message, 'SyntaxError');
}

export const bytesOf = (data) =>
  ArrayBuffer.isView(data)
    ? new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength))
    : new Uint8Array(data.slice(0));

/** Checks what a JSON Web Key says it's for. */
export function checkJwk(jwk, usages, extractable, use) {
  if (usages.length > 0 && jwk.use !== undefined && jwk.use !== use) {
    throw failure('Invalid JWK "use" Parameter', 'DataError');
  }
  if (jwk.key_ops !== undefined) {
    if (new Set(jwk.key_ops).size < jwk.key_ops.length) throw failure('Duplicate key operation', 'DataError');
    if (usages.some((usage) => !jwk.key_ops.includes(usage))) {
      throw failure('Key operations and usage mismatch', 'DataError');
    }
  }
  if (jwk.ext === false && extractable) {
    throw failure('JWK "ext" Parameter and extractable mismatch', 'DataError');
  }
}
