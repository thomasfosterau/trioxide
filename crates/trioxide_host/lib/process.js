// node:process

import { EventEmitter } from 'events';
import { checkString, codedError, invalidArgumentType } from 'internal/errors';
import { provided } from 'internal/optional';
import { architecture, change_directory, executable, kill as send, listen, unwatch, watch } from 'native:process';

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

Object.assign(process, {
  arch: architecture(),
  argv0: process.argv[0],
  config: Object.freeze({ target_defaults: Object.freeze({}), variables: Object.freeze({}) }),
  execArgv: [],
  execPath: executable(),
  features: { inspector: false, typescript: false },
  release: { name: 'node' },
  title: process.argv[0],
  version: `v${NODE}`,
  chdir(directory) {
    checkString(directory, 'directory');
    if (!change_directory(directory)) {
      throw codedError(Error, 'ENOENT', `ENOENT: no such file or directory, chdir ${process.cwd()} -> '${directory}'`);
    }
  },
  kill(pid, signal = 'SIGTERM') {
    if (typeof pid !== 'number') throw invalidArgumentType('pid', 'of type number', pid);
    const number = typeof signal === 'number' ? signal : SIGNALS[signal];
    if (number === undefined) throw codedError(TypeError, 'ERR_UNKNOWN_SIGNAL', `Unknown signal: ${signal}`);
    const failed = send(pid, number);
    if (failed === 0) return true;
    const code = ERRORS[failed] ?? 'EINVAL';
    throw Object.assign(new Error(`kill ${code}`), { errno: -failed, code, syscall: 'kill' });
  },
  emitWarning(warning, type = 'Warning', code = undefined) {
    let options = {};
    if (type !== null && typeof type === 'object') {
      options = type;
      type = options.type ?? 'Warning';
      code = options.code;
    }
    if (typeof warning === 'string') {
      const error = new Error(warning);
      error.name = String(type);
      if (code !== undefined) error.code = code;
      if (options.detail !== undefined) error.detail = options.detail;
      warning = error;
    }
    process.nextTick(() => {
      const shown = warning.code ? `[${warning.code}] ` : '';
      process.stderr.write(`(node:${process.pid}) ${shown}${warning}\n`);
      if (warning.detail !== undefined) process.stderr.write(`${warning.detail}\n`);
      process.emit('warning', warning);
    });
  },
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

provided('process/channel')?.();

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
    return process.emit(event, args[0], 'uncaughtException');
  }
  return process.emit(event, ...args);
});

export default process;
export const {
  arch,
  argv,
  argv0,
  chdir,
  config,
  cwd,
  emitWarning,
  env,
  execArgv,
  execPath,
  exit,
  features,
  hrtime,
  kill,
  nextTick,
  pid,
  platform,
  release,
  stderr,
  stdin,
  stdout,
  title,
  uptime,
  version,
  versions,
} = process;
