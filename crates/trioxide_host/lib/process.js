// node:process

import { EventEmitter } from 'events';
import {
  checkInteger, checkString, codedError, invalidArgumentType,
} from 'internal/errors';
import { builtInModules, provided } from 'internal/optional';
import {
  abort as crash, architecture, change_directory, executable, kill as send, listen, parent, unwatch, watch,
} from 'native:process';

// The runtime makes the object, with what most programs use. This is the rest.
const { process } = globalThis;

Object.setPrototypeOf(process, Object.create(EventEmitter.prototype, {
  constructor: { value: function process() {}, writable: true, enumerable: false, configurable: true },
}));
EventEmitter.call(process);

/** The signals that have the same number on every system that has them. */
const SIGNALS = {
  __proto__: null,
  SIGHUP: 1,
  SIGINT: 2,
  SIGQUIT: 3,
  SIGABRT: 6,
  SIGKILL: 9,
  SIGPIPE: 13,
  SIGALRM: 14,
  SIGTERM: 15,
  ...(process.platform === 'linux'
    ? { SIGUSR1: 10, SIGUSR2: 12, SIGCHLD: 17, SIGCONT: 18, SIGSTOP: 19, SIGWINCH: 28 }
    : { SIGSTOP: 17, SIGCONT: 19, SIGCHLD: 20, SIGWINCH: 28, SIGUSR1: 30, SIGUSR2: 31 }),
};
const ERRORS = { __proto__: null, 1: 'EPERM', 3: 'ESRCH' };

/** The version of Node that the modules follow. */
const NODE = '22.24.0';

let capture = null;

function callIfThere(it, name) {
  if (it == null) return;
  const own = it[Symbol.for(`nodejs.${name}`)] || it[name];
  if (typeof own === 'function') Reflect.apply(own, it, []);
}

Object.assign(process, {
  arch: architecture(),
  argv0: process.argv[0],
  debugPort: 9229,
  domain: null,
  config: Object.freeze({ target_defaults: Object.freeze({}), variables: Object.freeze({}) }),
  execArgv: [],
  execPath: executable(),
  features: {
    inspector: false,
    debug: false,
    uv: false,
    ipv6: true,
    tls_alpn: true,
    tls_sni: true,
    tls_ocsp: true,
    tls: true,
    openssl_is_boringssl: false,
    cached_builtins: true,
    require_module: true,
    typescript: false,
  },
  ppid: parent(),
  release: { name: 'node' },
  title: process.argv[0],
  version: `v${NODE}`,
  chdir(directory) {
    checkString(directory, 'directory');
    if (!change_directory(directory)) {
      throw codedError(Error, 'ENOENT', `ENOENT: no such file or directory, chdir ${process.cwd()} -> '${directory}'`);
    }
  },
  kill(pid, signal) {
    // As Node has it, so that '12' is a number, too.
    if (pid != (pid | 0)) throw invalidArgumentType('pid', 'of type number', pid);
    const isNumber = signal === (signal | 0);
    const number = isNumber ? signal : SIGNALS[signal || 'SIGTERM'];
    if (number === undefined) throw codedError(TypeError, 'ERR_UNKNOWN_SIGNAL', `Unknown signal: ${signal}`);
    const failed = send(pid, number);
    if (failed === 0) return true;
    const code = ERRORS[failed] ?? 'EINVAL';
    throw Object.assign(new Error(`kill ${code}`), { errno: -failed, code, syscall: 'kill' });
  },
  emitWarning(warning, type, code, constructor) {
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
      Error.captureStackTrace(error, constructor || process.emitWarning);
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
      process.emit('warning', warning);
    });
  },
  abort: () => crash(),
  /** Which flags `NODE_OPTIONS` may have: none, as nothing reads it */
  allowedNodeEnvironmentFlags: Object.freeze(new Set()),
  assert(condition, message) {
    if (!condition) throw codedError(Error, 'ERR_ASSERTION', message || 'assertion error');
  },
  getBuiltinModule(id) {
    checkString(id, 'id');
    return builtInModules.get(id.startsWith('node:') ? id.slice(5) : id);
  },
  hasUncaughtExceptionCaptureCallback: () => capture !== null || Boolean(provided('process/domain')?.hears()),
  setUncaughtExceptionCaptureCallback(callback) {
    if (callback !== null) {
      if (typeof callback !== 'function') {
        throw invalidArgumentType('fn', 'of type function or null', callback);
      }
      if (capture !== null) {
        throw codedError(
          Error,
          'ERR_UNCAUGHT_EXCEPTION_CAPTURE_ALREADY_SET',
          '`process.setupUncaughtExceptionCapture()` was called while a capture callback was already active',
        );
      }
    }
    capture = callback;
  },
  openStdin() {
    process.stdin.resume();
    return process.stdin;
  },
  ref: (it) => callIfThere(it, 'ref'),
  unref: (it) => callIfThere(it, 'unref'),
  setSourceMapsEnabled(isEnabled) {
    if (typeof isEnabled !== 'boolean') throw invalidArgumentType('enabled', 'of type boolean', isEnabled);
  },
  sourceMapsEnabled: false,
});
Object.defineProperty(process, 'versions', {
  value: Object.freeze({ node: NODE }),
  enumerable: true,
});

// Streams, in the programs that use them as such. What isn't one can only be written to.
for (const name of ['stdin', 'stdout', 'stderr']) {
  const part = provided(name === 'stdin' ? 'process/input' : 'process/output');
  if (part === undefined) continue;
  Object.defineProperty(process, name, {
    get: () => (name === 'stdin' ? part() : part()[name]),
    set(value) {
      Object.defineProperty(process, name, { value, writable: true });
    },
    enumerable: true,
    configurable: true,
  });
}

// The runtime reads this when the program ends.
let exitCode = process.exitCode;
Object.defineProperty(process, 'exitCode', {
  get: () => exitCode,
  set(code) {
    if (code !== null && code !== undefined) {
      let value = code;
      if (typeof code === 'string' && code !== '' && !Number.isNaN(Number(code))) value = Number(code);
      checkInteger(value, 'code');
      code = value;
    }
    exitCode = code ?? undefined;
  },
  enumerable: true,
  configurable: false,
});

provided('process/channel')?.();
for (const part of ['usage', 'credentials', 'environment', 'finalization']) {
  provided(`process/${part}`)?.(process);
}

const isSignal = (event) => typeof event === 'string' && event.startsWith('SIG');
process.on('newListener', (event) => {
  if (!isSignal(event) || process.listenerCount(event) > 0) return;
  if (!watch(event, () => process.emit(event, event, SIGNALS[event]))) {
    throw codedError(Error, 'EINVAL', 'uv_signal_start EINVAL');
  }
});
process.on('removeListener', (event) => {
  if (isSignal(event) && process.listenerCount(event) === 0) unwatch(event);
});

listen((event, args) => {
  if (event === 'exit') process._exiting = true;
  if (event === 'uncaughtException') {
    process.emit('uncaughtExceptionMonitor', args[0], 'uncaughtException');
    if (capture !== null) {
      capture(args[0]);
      return true;
    }
    if (provided('process/domain')?.handle(args[0])) return true;
    return process.emit(event, args[0], 'uncaughtException');
  }
  if (event === 'unhandledRejection' && provided('process/domain')?.reject(args[0])) return true;
  return process.emit(event, ...args);
});

export default process;
export const {
  abort,
  allowedNodeEnvironmentFlags,
  arch,
  argv,
  argv0,
  assert,
  availableMemory,
  chdir,
  config,
  constrainedMemory,
  cpuUsage,
  cwd,
  debugPort,
  domain,
  emitWarning,
  env,
  execArgv,
  execPath,
  execve,
  exit,
  features,
  finalization,
  getBuiltinModule,
  getegid,
  geteuid,
  getgid,
  getgroups,
  getuid,
  hasUncaughtExceptionCaptureCallback,
  hrtime,
  initgroups,
  kill,
  loadEnvFile,
  memoryUsage,
  nextTick,
  openStdin,
  pid,
  platform,
  ppid,
  ref,
  release,
  resourceUsage,
  setSourceMapsEnabled,
  setUncaughtExceptionCaptureCallback,
  setegid,
  seteuid,
  setgid,
  setgroups,
  setuid,
  sourceMapsEnabled,
  stderr,
  stdin,
  stdout,
  threadCpuUsage,
  title,
  umask,
  unref,
  uptime,
  version,
  versions,
} = process;
