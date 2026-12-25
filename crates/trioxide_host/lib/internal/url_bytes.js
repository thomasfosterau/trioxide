// `fileURLToPathBuffer` of node:url, as paths needn't be text.

import { Buffer } from 'buffer';
import { checkFileUrl, pathOf } from 'internal/file_url';
import { provide } from 'internal/optional';

provide('url/bytes', (url) => {
  if (process.platform === 'win32') return Buffer.from(pathOf(url));
  checkFileUrl(url);
  const path = url.pathname.replace(/%([\da-f]{2})/gi, (_, code) => String.fromCharCode(parseInt(code, 16)));
  return Buffer.from(path, 'latin1');
});
