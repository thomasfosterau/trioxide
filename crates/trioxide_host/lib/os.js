// node:os.

import { Buffer } from 'buffer';
import { checkInteger, describedError, describeSystemError } from 'internal/errors';
import {
  architecture,
  errors,
  interfaces,
  load,
  loading,
  memory,
  names,
  parallelism,
  priority,
  processors,
  set_priority,
  signals,
  uptime as nativeUptime,
  user,
} from 'native:os';

const isWindows = process.platform === 'win32';
const table = (pairs) => Object.assign({ __proto__: null }, Object.fromEntries(pairs));

const numbers = {
  PRIORITY_LOW: 19,
  PRIORITY_BELOW_NORMAL: 10,
  PRIORITY_NORMAL: 0,
  PRIORITY_ABOVE_NORMAL: -7,
  PRIORITY_HIGH: -14,
  PRIORITY_HIGHEST: -20,
};
export const constants = {
  __proto__: null,
  UV_UDP_REUSEADDR: 4,
  dlopen: table(loading()),
  errno: table(errors()),
  signals: Object.freeze(table(signals())),
  priority: { __proto__: null, ...numbers },
};

export const EOL = isWindows ? '\r\n' : '\n';
export const devNull = isWindows ? '\\\\.\\nul' : '/dev/null';

const [kind, version_, versionName, machineName] = names();

function failed(syscall, [code, errno]) {
  return describedError('ERR_SYSTEM_ERROR', 'A system error occurred', {
    errno,
    code,
    message: describeSystemError(code),
    syscall,
  });
}

/** `${os.arch}` gives what `os.arch()` does. */
function convertible(name, get) {
  Object.defineProperty(get, 'name', { value: name, configurable: true });
  get[Symbol.toPrimitive] = () => get();
  return get;
}

export const arch = convertible('arch', () => architecture());
export const availableParallelism = convertible('availableParallelism', () => parallelism());
export const endianness = convertible('endianness', () => 'LE');
export const freemem = convertible('freemem', () => memory()[1]);
export const homedir = convertible('homedir', () => {
  const own = process.env[isWindows ? 'USERPROFILE' : 'HOME'];
  return own || userInfo().homedir;
});
export const hostname = convertible('hostname', () => names()[4]);
export const machine = convertible('machine', () => machineName);
export const platform = convertible('platform', () => process.platform);
export const release = convertible('release', () => version_);
export const tmpdir = convertible('tmpdir', () => {
  const { env } = process;
  const own = isWindows
    ? env.TEMP || env.TMP || `${env.SystemRoot || env.windir}\\temp`
    : env.TMPDIR || env.TMP || env.TEMP || '/tmp';
  const isRoot = own.length === 1 || own.endsWith(':\\');
  return own.endsWith(isWindows ? '\\' : '/') && !isRoot ? own.slice(0, -1) : own;
});
export const totalmem = convertible('totalmem', () => memory()[0]);
export const type = convertible('type', () => kind);
export const uptime = convertible('uptime', () => nativeUptime());
export const version = convertible('version', () => versionName);

export function cpus() {
  const values = processors();
  const result = [];
  for (let index = 0; index < values.length; index += 7) {
    const [model, speed, user, nice, sys, idle, irq] = values.slice(index, index + 7);
    result.push({ model, speed, times: { user, nice, sys, idle, irq } });
  }
  return result;
}

export function loadavg() {
  return load();
}

export function networkInterfaces() {
  const result = {};
  for (const [name, address, netmask, family, mac, internal, length, scopeid] of interfaces()) {
    const cidr = length === null ? null : `${address}/${length}`;
    const entry = { address, netmask, family, mac, internal, cidr };
    if (scopeid !== undefined) entry.scopeid = scopeid;
    (result[name] ??= []).push(entry);
  }
  return result;
}

const checkInt32 = (value, name) => checkInteger(value, name, -(2 ** 31), 2 ** 31 - 1);

export function getPriority(pid = 0) {
  checkInt32(pid, 'pid');
  const result = priority(pid);
  if (typeof result !== 'number') throw failed('uv_os_getpriority', result);
  return result;
}

export function setPriority(pid, priority) {
  const [process, own] = priority === undefined ? [0, pid] : [pid, priority];
  checkInt32(process, 'pid');
  checkInteger(own, 'priority', -20, 19);
  const failure = set_priority(process, own);
  if (failure !== undefined) throw failed('uv_os_setpriority', failure);
}

export function userInfo(options) {
  const result = user();
  if (result.length === 2) throw failed('uv_os_get_passwd', result);
  const [uid, gid, ...texts] = result;
  const encoding = typeof options === 'object' ? options?.encoding : undefined;
  const [username, homedir, shell] = texts.map((text) => {
    if (text === null || encoding === undefined || encoding === 'utf8') return text;
    const bytes = Buffer.from(text);
    return encoding === 'buffer' ? bytes : bytes.toString(encoding);
  });
  return { __proto__: null, uid, gid, username, homedir, shell };
}

const os = {
  arch,
  availableParallelism,
  cpus,
  endianness,
  freemem,
  getPriority,
  homedir,
  hostname,
  loadavg,
  networkInterfaces,
  platform,
  release,
  setPriority,
  tmpdir,
  totalmem,
  type,
  userInfo,
  uptime,
  version,
  machine,
};
Object.defineProperties(os, {
  constants: { value: constants, enumerable: true },
  EOL: { value: EOL, enumerable: true, configurable: true },
  devNull: { value: devNull, enumerable: true, configurable: true },
});
export default os;
