// `process.emitWarning`, also for modules that `node:process` itself needs.

import { checkString, invalidArgumentType } from 'internal/errors';

const { process } = globalThis;

export function emitWarning(warning, type, code, constructor) {
  let detail;
  if (type !== null && typeof type === 'object' && !Array.isArray(type)) {
    constructor = type.ctor;
    code = type.code;
    if (typeof type.detail === 'string') detail = type.detail;
    type = type.type || 'Warning';
  } else if (typeof type === 'function') {
    constructor = type;
    code = undefined;
    type = 'Warning';
  }
  if (type !== undefined) checkString(type, 'type');
  if (typeof code === 'function') {
    constructor = code;
    code = undefined;
  } else if (code !== undefined) {
    checkString(code, 'code');
  }
  if (typeof warning === 'string') {
    const error = new Error(warning);
    error.name = String(type || 'Warning');
    if (code !== undefined) error.code = code;
    if (detail !== undefined) error.detail = detail;
    Error.captureStackTrace(error, constructor || emitWarning);
    warning = error;
  } else if (!(warning instanceof Error)) {
    throw invalidArgumentType('warning', 'of type string or an instance of Error', warning);
  }
  const isDeprecation = warning.name === 'DeprecationWarning';
  if (isDeprecation && process.noDeprecation) return;
  if (isDeprecation && process.throwDeprecation) {
    process.nextTick(() => {
      throw warning;
    });
    return;
  }
  process.nextTick(() => {
    const isTraced = process.traceProcessWarnings || (isDeprecation && process.traceDeprecation);
    const shown = warning.code ? `[${warning.code}] ` : '';
    const text = isTraced && warning.stack ? warning.stack : warning;
    process.stderr.write(`(node:${process.pid}) ${shown}${text}\n`);
    if (typeof warning.detail === 'string') process.stderr.write(`${warning.detail}\n`);
    process.emit?.('warning', warning);
  });
}
