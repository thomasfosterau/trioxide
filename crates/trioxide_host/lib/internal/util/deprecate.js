// `util.deprecate`.

/** The codes that programs were warned of. */
const warned = new Set();

export function deprecate(original, message, code) {
  let isWarned = false;
  function deprecated(...args) {
    if (!isWarned) {
      isWarned = true;
      if (code === undefined || !warned.has(code)) {
        warned.add(code);
        const label = code ? `[${code}] ` : '';
        process.stderr.write(`(node:${process.pid}) ${label}DeprecationWarning: ${message}\n`);
      }
    }
    return new.target
      ? Reflect.construct(original, args, new.target)
      : Reflect.apply(original, this, args);
  }
  Object.setPrototypeOf(deprecated, original);
  if (original.prototype) deprecated.prototype = original.prototype;
  return deprecated;
}
