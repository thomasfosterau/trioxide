// The path that a file's URL stands for.

import { codedError } from 'internal/errors';

const isWindows = process.platform === 'win32';

/** Whether an object is a URL, of whichever class. */
export const isUrl = (value) =>
  Boolean(value?.href && value.protocol && value.auth === undefined && value.path === undefined);

export function checkFileUrl({ protocol, hostname }) {
  if (protocol !== 'file:') {
    throw codedError(TypeError, 'ERR_INVALID_URL_SCHEME', 'The URL must be of scheme file');
  }
  if (!isWindows && hostname !== '') {
    throw codedError(
      TypeError,
      'ERR_INVALID_FILE_URL_HOST',
      `File URL host must be "localhost" or empty on ${process.platform}`,
    );
  }
}

export function pathOf(url) {
  checkFileUrl(url);
  const { hostname, pathname } = url;
  if (isWindows ? /%2f|%5c/i.test(pathname) : /%2f/i.test(pathname)) {
    throw codedError(
      TypeError,
      'ERR_INVALID_FILE_URL_PATH',
      `File URL path must not include encoded ${isWindows ? '\\ or ' : ''}/ characters`,
    );
  }
  const path = decodeURIComponent(pathname);
  if (!isWindows) return path;
  const own = path.replaceAll('/', '\\');
  if (hostname !== '') return `\\\\${hostname}${own}`;
  if (!/^\\[a-z]:/i.test(own)) {
    throw codedError(TypeError, 'ERR_INVALID_FILE_URL_PATH', 'File URL path must be absolute');
  }
  return own.slice(1);
}
