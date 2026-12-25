// `node:sea`, about what Node itself makes of a program and its files. This isn't one of those.

import { checkString, codedError } from 'internal/errors';

function fail() {
  throw codedError(
    Error,
    'ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION',
    'Operation cannot be invoked when not in a single-executable application',
  );
}

export const isSea = () => false;

export function getRawAsset(key) {
  checkString(key, 'key');
  fail();
}

export function getAsset(key, encoding) {
  if (encoding !== undefined) checkString(encoding, 'encoding');
  getRawAsset(key);
}

export const getAssetAsBlob = (key) => getRawAsset(key);
export const getAssetKeys = () => fail();

export default { isSea, getAsset, getRawAsset, getAssetAsBlob, getAssetKeys };
