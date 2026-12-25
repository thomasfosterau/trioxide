// node:child_process.

import { Buffer } from 'buffer';
import { addAbortListener } from 'events';
import {
  ChildProcess,
  runSync,
  signalNumber,
  stdioList,
} from 'internal/child_process';
import {
  AbortError,
  checkBoolean,
  checkFunction,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { pathOf } from 'internal/file_url';
import { resolve } from 'path';
import { promisify } from 'util';
import { has_module } from 'native:child';

const { clearTimeout, setTimeout } = globalThis;
const MAX_BUFFER = 1024 * 1024;

function checkNulls(value, name) {
  if (typeof value === 'string' && value.includes('\0')) {
    throw invalidArgumentValue(name, value, 'must be a string without null bytes');
  }
}

function checkPath(path, name) {
  if (path instanceof URL) path = pathOf(path);
  if (typeof path !== 'string' && !ArrayBuffer.isView(path)) {
    throw invalidArgumentType(name, 'of type string or an instance of Buffer or URL', path);
  }
  checkNulls(path, name);
  return String(path);
}

function checkTimeout(timeout) {
  if (timeout != null && !(Number.isInteger(timeout) && timeout >= 0)) {
    throw outOfRange('timeout', 'an unsigned integer', timeout);
  }
}

function checkMaxBuffer(size) {
  if (size != null && !(typeof size === 'number' && size >= 0)) {
    throw outOfRange('options.maxBuffer', 'a positive number', size);
  }
}

function checkSignal(signal) {
  if (typeof signal === 'string' || typeof signal === 'number') return signalNumber(signal);
  if (signal != null) throw invalidArgumentType('options.killSignal', 'one of type string or number', signal);
  return signal;
}

function checkIdentity(value, name) {
  if (value != null && value !== (value | 0)) throw invalidArgumentType(name, 'int32', value);
}

/** Where the module is among the arguments, if they make this program run one of its own. */
function moduleIndex(file, args, cwd, isFork) {
  if (file !== process.execPath) return -1;
  const index = args.findIndex((argument) => !`${argument}`.startsWith('-'));
  if (index === -1) return -1;
  return isFork || has_module(resolve(cwd ?? '.', `${args[index]}`)) ? index : -1;
}

function normalize(file, args, options, isFork = false) {
  checkString(file, 'file');
  checkNulls(file, 'file');
  if (file.length === 0) throw invalidArgumentValue('file', file, 'cannot be empty');
  if (Array.isArray(args)) args = args.slice();
  else if (args == null) args = [];
  else if (typeof args !== 'object') throw invalidArgumentType('args', 'of type object', args);
  else {
    options = args;
    args = [];
  }
  args.forEach((argument, index) => checkNulls(argument, `args[${index}]`));
  if (options === undefined) options = {};
  else checkObject(options, 'options');
  options = { ...options };
  let { cwd } = options;
  const { argv0, detached, gid, shell, uid, windowsHide, windowsVerbatimArguments } = options;
  if (cwd != null) cwd = checkPath(cwd, 'options.cwd');
  if (detached != null) checkBoolean(detached, 'options.detached');
  checkIdentity(uid, 'options.uid');
  checkIdentity(gid, 'options.gid');
  if (shell != null && typeof shell !== 'boolean' && typeof shell !== 'string') {
    throw invalidArgumentType('options.shell', 'one of type boolean or string', shell);
  }
  if (argv0 != null) {
    checkString(argv0, 'options.argv0');
    checkNulls(argv0, 'options.argv0');
  }
  if (windowsHide != null) checkBoolean(windowsHide, 'options.windowsHide');
  if (windowsVerbatimArguments != null) checkBoolean(windowsVerbatimArguments, 'options.windowsVerbatimArguments');

  let own = -1;
  if (shell) {
    checkNulls(shell, 'options.shell');
    const command = args.length > 0 ? `${file} ${args.join(' ')}` : file;
    file = typeof shell === 'string' ? shell : '/bin/sh';
    args = ['-c', command];
  } else own = moduleIndex(file, args, cwd, isFork);
  args.unshift(typeof argv0 === 'string' ? argv0 : file);

  const env = options.env || process.env;
  const envPairs = [];
  // As in Node, this has what the prototypes do.
  for (const name in env) {
    const value = env[name];
    if (value === undefined) continue;
    checkNulls(name, `options.env['${name}']`);
    checkNulls(value, `options.env['${name}']`);
    envPairs.push(name, `${value}`);
  }
  if (own !== -1) envPairs.push('TRIOXIDE_MODULE', String(own));
  return { ...options, args, cwd, detached: Boolean(detached), envPairs, file };
}

export function spawn(file, args, options) {
  return start(normalize(file, args, options));
}

function start(options) {
  const { signal, timeout } = options;
  checkTimeout(timeout);
  if (signal !== undefined && (signal === null || typeof signal !== 'object' || !('aborted' in signal))) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
  const killSignal = checkSignal(options.killSignal) ?? undefined;
  const child = new ChildProcess();
  child.spawn(options);

  if (timeout > 0) {
    const timer = setTimeout(() => {
      try {
        child.kill(killSignal);
      } catch (error) {
        child.emit('error', error);
      }
    }, timeout);
    child.once('exit', () => clearTimeout(timer));
  }

  if (signal) {
    const abort = () => {
      try {
        if (child.kill(killSignal)) child.emit('error', new AbortError(undefined, { cause: signal.reason }));
      } catch (error) {
        child.emit('error', error);
      }
    };
    if (signal.aborted) process.nextTick(abort);
    else {
      const listening = addAbortListener(signal, abort);
      child.once('exit', () => listening[Symbol.dispose]());
    }
  }
  return child;
}

export function fork(modulePath, args = [], options = undefined) {
  const path = checkPath(modulePath, 'modulePath');
  if (args == null) args = [];
  else if (typeof args === 'object' && !Array.isArray(args)) {
    options = args;
    args = [];
  } else if (!Array.isArray(args)) throw invalidArgumentType('args', 'an instance of Array', args);
  if (options != null) checkObject(options, 'options');
  options = { ...options, shell: false };
  options.execPath ||= process.execPath;
  checkNulls(options.execPath, 'options.execPath');
  const execArgv = options.execArgv || process.execArgv;
  execArgv.forEach((argument, index) => checkNulls(argument, `options.execArgv[${index}]`));
  if (typeof options.stdio === 'string') options.stdio = stdioList(options.stdio, 'ipc');
  else if (!Array.isArray(options.stdio)) options.stdio = stdioList(options.silent ? 'pipe' : 'inherit', 'ipc');
  else if (!options.stdio.includes('ipc')) {
    throw codedError(
      Error,
      'ERR_CHILD_PROCESS_IPC_REQUIRED',
      "Forked processes must have an IPC channel, missing value 'ipc' in options.stdio",
    );
  }
  return start(normalize(options.execPath, [...execArgv, path, ...args], options, true));
}

function readFileArguments(file, args, options, callback) {
  if (Array.isArray(args)) args = args.slice();
  else if (args != null && typeof args === 'object') {
    callback = options;
    options = args;
    args = null;
  } else if (typeof args === 'function') {
    callback = args;
    options = null;
    args = null;
  }
  args ??= [];
  if (typeof options === 'function') callback = options;
  else if (options != null) checkObject(options, 'options');
  if (typeof options === 'function' || options == null) options = {};
  if (callback != null) checkFunction(callback, 'callback');
  if (options.argv0 != null) {
    checkString(options.argv0, 'options.argv0');
    checkNulls(options.argv0, 'options.argv0');
  }
  return { file, args, options, callback };
}

function readCommand(command, options, callback) {
  checkString(command, 'command');
  checkNulls(command, 'command');
  if (typeof options === 'function') {
    callback = options;
    options = undefined;
  }
  options = { ...options };
  options.shell = typeof options.shell === 'string' ? options.shell : true;
  return { command, options, callback };
}

const joined = (chunks, isText) => (isText ? chunks.join('') : Buffer.concat(chunks));

export function execFile(...given) {
  const { file, args, options: own, callback } = readFileArguments(...given);
  const options = {
    encoding: 'utf8',
    timeout: 0,
    maxBuffer: MAX_BUFFER,
    killSignal: 'SIGTERM',
    cwd: null,
    env: null,
    shell: false,
    ...own,
  };
  checkTimeout(options.timeout);
  checkMaxBuffer(options.maxBuffer);
  const killSignal = checkSignal(options.killSignal) ?? undefined;
  const { cwd, env, gid, shell, signal, uid, maxBuffer } = options;
  const child = spawn(file, args, {
    cwd,
    env,
    gid,
    shell,
    signal,
    uid,
    windowsHide: Boolean(options.windowsHide),
    windowsVerbatimArguments: Boolean(options.windowsVerbatimArguments),
  });

  const isKnown = options.encoding !== 'buffer' && Buffer.isEncoding(options.encoding);
  const encoding = isKnown ? options.encoding : null;
  const outputs = { stdout: [], stderr: [] };
  let error = null;
  let isKilled = false;
  let hasExited = false;
  let timer;

  function finish(code, signalCode) {
    if (hasExited) return;
    hasExited = true;
    clearTimeout(timer);
    if (!callback) return;
    const [stdout, stderr] = ['stdout', 'stderr'].map((name) =>
      joined(outputs[name], Boolean(encoding || child[name]?.readableEncoding)),
    );
    if (!error && code === 0 && signalCode === null) {
      callback(null, stdout, stderr);
      return;
    }
    const command = args.length > 0 ? `${file} ${args.join(' ')}` : file;
    error ||= Object.assign(new Error(`Command failed: ${command}\n${stderr}`), {
      code,
      killed: child.killed || isKilled,
      signal: signalCode,
    });
    error.cmd = command;
    callback(error, stdout, stderr);
  }

  function kill() {
    child.stdout?.destroy();
    child.stderr?.destroy();
    isKilled = true;
    try {
      child.kill(killSignal);
    } catch (failure) {
      error = failure;
      finish();
    }
  }
  if (options.timeout > 0) timer = setTimeout(kill, options.timeout);

  for (const name of ['stdout', 'stderr']) {
    const stream = child[name];
    if (!stream) continue;
    if (encoding) stream.setEncoding(encoding);
    let length = 0;
    stream.on('data', (chunk) => {
      const own = stream.readableEncoding;
      const size = own ? Buffer.byteLength(chunk, own) : chunk.length;
      length += size;
      if (length <= maxBuffer) {
        outputs[name].push(chunk);
        return;
      }
      outputs[name].push(chunk.slice(0, maxBuffer - (length - size)));
      error = codedError(RangeError, 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER', `${name} maxBuffer length exceeded`);
      kill();
    });
  }
  child.addListener('close', finish);
  child.addListener('error', (failure) => {
    error = failure;
    child.stdout?.destroy();
    child.stderr?.destroy();
    finish();
  });
  return child;
}

export function exec(...given) {
  const { command, options, callback } = readCommand(...given);
  return execFile(command, options, callback);
}

for (const own of [exec, execFile]) {
  const { name } = own;
  const promised = (...args) => {
    const { promise, resolve: fulfil, reject } = Promise.withResolvers();
    promise.child = own(...args, (error, stdout, stderr) => {
      if (error === null) fulfil({ stdout, stderr });
      else reject(Object.assign(error, { stdout, stderr }));
    });
    return promise;
  };
  Object.defineProperty(promised, 'name', { value: name, configurable: true });
  Object.defineProperty(own, promisify.custom, { value: promised });
}

export function spawnSync(file, args, options) {
  options = { maxBuffer: MAX_BUFFER, ...normalize(file, args, options) };
  checkTimeout(options.timeout);
  checkMaxBuffer(options.maxBuffer);
  options.killSignal = checkSignal(options.killSignal);
  return runSync(options);
}

/** The output of a command, or its error. */
function outputOf(result, command, isShown) {
  if (isShown && result.stderr) process.stderr.write(result.stderr);
  const { error, status, stderr, stdout } = result;
  if (error) throw Object.assign(error, result);
  if (status === 0) return stdout;
  const more = stderr && stderr.length > 0 ? `\n${stderr}` : '';
  throw Object.assign(new Error(`Command failed: ${command}${more}`), result);
}

export function execFileSync(...given) {
  const { file, args, options } = readFileArguments(...given);
  const result = spawnSync(file, args, options);
  return outputOf(result, [options.argv0 || file, ...args].join(' '), !options.stdio);
}

export function execSync(...given) {
  const { command, options } = readCommand(...given);
  return outputOf(spawnSync(command, options), command, !options.stdio);
}

export function _forkChild() {
  throw new Error('A compiled program sets up its own channel');
}
export { ChildProcess };

export default {
  _forkChild,
  ChildProcess,
  exec,
  execFile,
  execFileSync,
  execSync,
  fork,
  spawn,
  spawnSync,
};
