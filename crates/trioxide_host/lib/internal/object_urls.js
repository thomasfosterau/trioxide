// The URLs of blobs (https://w3c.github.io/FileAPI/#url), which each thread has its own of.

import { copyBlob } from 'internal/blob';
import { randomUUID } from 'internal/crypto/random';
import { invalidArgumentType } from 'internal/errors';
import { provide } from 'internal/optional';

const PREFIX = 'nodedata:';

/** The blobs by the ids in their URLs */
const blobs = new Map();

function idOf(url) {
  const parsed = URL.parse(url);
  return parsed?.pathname.startsWith(PREFIX) ? parsed.pathname.slice(PREFIX.length) : undefined;
}

provide('objectUrls', {
  create(blob) {
    const copy = copyBlob(blob);
    if (copy === undefined) throw invalidArgumentType('obj', 'an instance of Blob', blob);
    const id = randomUUID();
    blobs.set(id, copy);
    return `blob:${PREFIX}${id}`;
  },
  revoke(url) {
    blobs.delete(idOf(`${url}`));
  },
  /** A new copy each time, as in Node. */
  resolve: (url) => copyBlob(blobs.get(idOf(`${url}`))),
});
