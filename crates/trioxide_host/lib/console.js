// node:console

import {
  checkInteger,
  checkObject,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { clearScreenDown, cursorTo } from 'internal/readline/cursor';
import { hasColors as isColored } from 'internal/util/colors';
import { format_duration, format_table, format_with_options, inspect } from 'native:util';

const { console: own, performance } = globalThis;

const kIsConsole = Symbol('kIsConsole');
const kCounts = Symbol('kCounts');
const kIndentation = Symbol('kIndentation');
const kSettings = Symbol('kSettings');

const ignore = () => {};

function checkStream(stream, name) {
  if (typeof stream?.write === 'function') return;
  throw codedError(TypeError, 'ERR_CONSOLE_WRITABLE_STREAM', `Console expects a writable stream instance for ${name}`);
}

const hidden = (value) => ({ value, writable: true, enumerable: false, configurable: true });

export function Console(first, ...others) {
  if (new.target === undefined) return new Console(first, ...others);
  const isOptions = first && typeof first.write !== 'function';
  const options = isOptions ? first : { stdout: first, stderr: others[0], ignoreErrors: others[1] };
  const { stdout, stderr = stdout, ignoreErrors = true, colorMode = 'auto' } = options;
  const { inspectOptions, groupIndentation = 2 } = options;
  checkStream(stdout, 'stdout');
  checkStream(stderr, 'stderr');
  if (!['auto', true, false].includes(colorMode)) {
    throw invalidArgumentValue('colorMode', colorMode, "must be one of: 'auto', true, false");
  }
  checkInteger(groupIndentation, 'groupIndentation', 0, 1000);
  if (inspectOptions !== undefined) {
    checkObject(inspectOptions, 'options.inspectOptions');
    if (inspectOptions.colors !== undefined && options.colorMode !== undefined) {
      throw codedError(
        TypeError,
        'ERR_INCOMPATIBLE_OPTION_PAIR',
        'Option "options.inspectOptions.color" cannot be used in combination with option "colorMode"',
      );
    }
  }
  for (const key of Object.keys(Console.prototype)) {
    this[key] = this[key].bind(this);
    Object.defineProperty(this[key], 'name', { value: key });
  }
  Object.defineProperties(this, {
    _stdout: hidden(stdout),
    _stderr: hidden(stderr),
    _ignoreErrors: hidden(Boolean(ignoreErrors)),
    _times: hidden(new Map()),
    [kCounts]: hidden(new Map()),
    [kIndentation]: hidden(''),
    [kSettings]: hidden({ colorMode, inspectOptions, groupIndentation }),
    [kIsConsole]: hidden(true),
    [Symbol.toStringTag]: { value: 'console', configurable: true },
  });
}

function put(own, stream, message) {
  const indentation = own[kIndentation];
  const text = `${indentation}${indentation === '' ? message : message.replaceAll('\n', `\n${indentation}`)}\n`;
  if (!own._ignoreErrors) {
    stream.write(text);
    return;
  }
  // What goes wrong is not the concern of who logs.
  try {
    if (stream.listenerCount?.('error') === 0) stream.once('error', ignore);
    stream.write(text, (error) => {
      if (error && !stream._writableState?.errorEmitted && stream.listenerCount('error') === 0) {
        stream.once('error', ignore);
      }
    });
  } catch (error) {
    if (error instanceof RangeError) throw error;
  } finally {
    stream.removeListener?.('error', ignore);
  }
}

function optionsFor(own, stream) {
  const { colorMode, inspectOptions } = own[kSettings];
  const colors = colorMode === 'auto' ? isColored(stream) : colorMode;
  return { colors, ...inspectOptions };
}

const shown = (own, stream, args) =>
  args.length === 1 && typeof args[0] === 'string' ? args[0] : format_with_options(optionsFor(own, stream), ...args);

const warn = (message) => process.emitWarning(message);

function tellTime(own, name, label, data) {
  const start = own._times.get(label);
  if (start === undefined) {
    warn(`No such label '${label}' for console.${name}()`);
    return;
  }
  own.log('%s: %s', label, format_duration(performance.now() - start), ...data);
}

const methods = {
  log(...args) {
    put(this, this._stdout, shown(this, this._stdout, args));
  },
  warn(...args) {
    put(this, this._stderr, shown(this, this._stderr, args));
  },
  dir(value, options) {
    put(this, this._stdout, inspect(value, { customInspect: false, ...optionsFor(this, this._stdout), ...options }));
  },
  time(label = 'default') {
    const name = `${label}`;
    if (this._times.has(name)) warn(`Label '${name}' already exists for console.time()`);
    else this._times.set(name, performance.now());
  },
  timeEnd(label = 'default') {
    tellTime(this, 'timeEnd', `${label}`, []);
    this._times.delete(`${label}`);
  },
  timeLog(label = 'default', ...data) {
    tellTime(this, 'timeLog', `${label}`, data);
  },
  trace(...args) {
    const error = new Error(shown(this, this._stderr, args));
    error.name = 'Trace';
    this.error(error.stack.replace(/^Error/, 'Trace'));
  },
  assert(isTrue, ...args) {
    if (isTrue) return;
    if (typeof args[0] === 'string') args[0] = `Assertion failed: ${args[0]}`;
    else args.unshift('Assertion failed');
    this.warn(...args);
  },
  clear() {
    if (!this._stdout.isTTY || process.env.TERM === 'dumb') return;
    cursorTo(this._stdout, 0, 0);
    clearScreenDown(this._stdout);
  },
  count(label = 'default') {
    const name = `${label}`;
    const count = (this[kCounts].get(name) ?? 0) + 1;
    this[kCounts].set(name, count);
    this.log(`${name}: ${count}`);
  },
  countReset(label = 'default') {
    if (!this[kCounts].delete(`${label}`)) warn(`Count for '${label}' does not exist`);
  },
  group(...data) {
    if (data.length > 0) this.log(...data);
    this[kIndentation] += ' '.repeat(this[kSettings].groupIndentation);
  },
  groupEnd() {
    this[kIndentation] = this[kIndentation].slice(this[kSettings].groupIndentation);
  },
  table(data, columns) {
    if (columns !== undefined && !Array.isArray(columns)) {
      throw invalidArgumentType('properties', 'an instance of Array', columns);
    }
    if (data === null || typeof data !== 'object') this.log(data);
    else this.log(format_table(data, columns, optionsFor(this, this._stdout)));
  },
};
Object.assign(Console.prototype, methods, {
  debug: methods.log,
  info: methods.log,
  dirxml: methods.log,
  error: methods.warn,
  groupCollapsed: methods.group,
});
// Consoles are told by their mark, and the program's own has it too.
Object.defineProperty(Console, Symbol.hasInstance, { value: (value) => Boolean(value[kIsConsole]) });
Object.defineProperty(own, kIsConsole, hidden(true));
own.Console = Console;

export default own;
export const {
  assert,
  clear,
  count,
  countReset,
  debug,
  dir,
  dirxml,
  error,
  group,
  groupCollapsed,
  groupEnd,
  info,
  log,
  table,
  time,
  timeEnd,
  timeLog,
  trace,
  warn: warning,
} = own;
export { warning as warn };
