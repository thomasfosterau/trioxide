// `util.parseEnv`, which reads the format of `.env` files.

import { checkString } from 'internal/errors';
import { provide } from 'internal/optional';

export function parseEnv(content) {
  checkString(content, 'content');
  const result = {};
  let rest = content.replaceAll('\r', '');
  const line = () => {
    const end = rest.indexOf('\n');
    const own = end === -1 ? rest : rest.slice(0, end);
    rest = end === -1 ? '' : rest.slice(end + 1);
    return own;
  };
  while (rest !== '') {
    rest = rest.trimStart();
    const equals = rest.indexOf('=');
    const end = rest.indexOf('\n');
    if (rest.startsWith('#') || equals === -1 || (end !== -1 && end < equals)) {
      line();
      continue;
    }
    const key = rest.slice(0, equals).trim().replace(/^export /, '').trim();
    rest = rest.slice(equals + 1).replace(/^[^\S\n]+/, '');
    if (key === '') {
      line();
      continue;
    }
    const quote = rest[0];
    const close = ['"', "'", '`'].includes(quote) ? rest.indexOf(quote, 1) : -1;
    if (close !== -1) {
      // Quoted values may go over several lines.
      const value = rest.slice(1, close);
      result[key] = quote === '"' ? value.replaceAll('\\n', '\n') : value;
      rest = rest.slice(close + 1);
      line();
    } else {
      result[key] = line().split('#', 1)[0].trim();
    }
  }
  return result;
}

provide('parseEnv', parseEnv);
