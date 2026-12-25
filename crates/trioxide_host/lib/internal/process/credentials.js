// Whom the program runs as, and what else only POSIX systems have.

import {
  checkArray, checkInteger, checkObject, checkString, codedError, describeSystemError, invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';
import {
  execute, groups, ids, initialise_groups, set_group, set_groups, set_user,
} from 'native:credentials';
import { mask as setMask } from 'native:process';

function checkId(id, name) {
  if (typeof id === 'number') checkInteger(id, name, 0, 2 ** 32 - 1);
  else if (typeof id !== 'string') throw invalidArgumentType(name, 'one of type number or string', id);
}

/** Throws what the system said, and returns which argument stands for nobody. */
function finish(result, syscall) {
  if (!Array.isArray(result)) return result;
  const [code, errno] = result;
  throw Object.assign(new Error(`${code}: ${describeSystemError(code)}, ${syscall}`), { errno, code, syscall });
}

const unknown = (kind, id) =>
  codedError(Error, 'ERR_UNKNOWN_CREDENTIAL', `${kind} identifier does not exist: ${id}`);

function setter(kind, set, isEffective, syscall) {
  return (id) => {
    checkId(id, 'id');
    if (finish(set(id, isEffective), syscall)) throw unknown(kind, id);
  };
}

const posix = {
  getuid: () => ids()[0],
  geteuid: () => ids()[1],
  getgid: () => ids()[2],
  getegid: () => ids()[3],
  getgroups() {
    const all = groups();
    const own = ids()[3];
    if (!all.includes(own)) all.push(own);
    return all;
  },
  initgroups(user, extraGroup) {
    checkId(user, 'user');
    checkId(extraGroup, 'extraGroup');
    const result = finish(initialise_groups(user, extraGroup), 'initgroups');
    if (result === 1) throw unknown('User', user);
    if (result === 2) throw unknown('Group', extraGroup);
  },
  setgroups(all) {
    checkArray(all, 'groups');
    all.forEach((group, index) => checkId(group, `groups[${index}]`));
    const result = finish(set_groups(...all), 'setgroups');
    if (result) throw unknown('Group', all[result - 1]);
  },
  setegid: setter('Group', set_group, true, 'setegid'),
  seteuid: setter('User', set_user, true, 'seteuid'),
  setgid: setter('Group', set_group, false, 'setgid'),
  setuid: setter('User', set_user, false, 'setuid'),
};

function umask(mask) {
  if (mask === undefined) return setMask();
  let mode = mask;
  if (typeof mask === 'string') {
    if (!/^[0-7]+$/.test(mask)) {
      throw invalidArgumentValue('mask', mask, 'must be a 32-bit unsigned integer or an octal string');
    }
    mode = Number.parseInt(mask, 8);
  }
  checkInteger(mode, 'mask', 0, 2 ** 32 - 1);
  return setMask(mode & 0o777);
}

const hasNull = (text) => text.includes('\0');

function execve(path, args = [], env = process.env) {
  process.emitWarning(
    'process.execve is an experimental feature and might change at any time',
    'ExperimentalWarning',
  );
  checkString(path, 'execPath');
  checkArray(args, 'args');
  args.forEach((own, index) => {
    if (typeof own !== 'string' || hasNull(own)) {
      throw invalidArgumentValue(`args[${index}]`, own, 'must be a string without null bytes');
    }
  });
  checkObject(env, 'env');
  const variables = Object.entries(env).map(([name, value]) => {
    if (typeof value !== 'string' || hasNull(name) || hasNull(value)) {
      throw invalidArgumentValue('env', env, 'must be an object with string keys and values without null bytes');
    }
    return `${name}=${value}`;
  });
  const [code] = execute(path, args.length, ...args, ...variables);
  // As Node, which ends as a crash here.
  process.stderr.write(`process.execve failed with error code ${code}\n`);
  process.abort();
}

provide('process/credentials', (process) => {
  process.umask = umask;
  if (process.platform !== 'win32') Object.assign(process, posix, { execve });
});
