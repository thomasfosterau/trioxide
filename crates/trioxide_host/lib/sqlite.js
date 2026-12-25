// `node:sqlite`, over Turso's databases.

import { codedError } from 'internal/errors';
import { open as nativeOpen, set_caller } from 'native:sqlite';
import { setImmediate } from 'timers';

// What a native database does.
const PREPARE = 0;
const EXECUTE = 1;
const CLOSE = 2;
const IS_IN_TRANSACTION = 3;
const LOCATE = 4;
const CHANGES = 5;
const DEFINE = 6;
const DEFINE_AGGREGATE = 7;
const STATE = 8;
const COPY = 9;

// What a native statement does.
const RESET = 0;
const BIND = 1;
const CLEAR = 2;
const NEXT = 3;
const ALL = 4;
const RUN = 5;
const PARAMETERS = 6;
const COLUMNS = 7;
const EXPAND = 8;
const NAMES = 9;

const ERROR = 1;
const RANGE = 25;
const DESCRIPTIONS = {
  __proto__: null,
  1: 'SQL logic error',
  4: 'query aborted',
  5: 'database is locked',
  6: 'database table is locked',
  8: 'attempt to write a readonly database',
  9: 'interrupted',
  10: 'disk I/O error',
  11: 'database disk image is malformed',
  13: 'database or disk is full',
  14: 'unable to open database file',
  18: 'string or blob too big',
  19: 'constraint failed',
  25: 'column index out of range',
  26: 'file is not a database',
};

export const constants = {
  SQLITE_CHANGESET_OMIT: 0,
  SQLITE_CHANGESET_REPLACE: 1,
  SQLITE_CHANGESET_ABORT: 2,
  SQLITE_CHANGESET_DATA: 1,
  SQLITE_CHANGESET_NOTFOUND: 2,
  SQLITE_CHANGESET_CONFLICT: 3,
  SQLITE_CHANGESET_CONSTRAINT: 4,
  SQLITE_CHANGESET_FOREIGN_KEY: 5,
};

function sqliteError(code, message = DESCRIPTIONS[code]) {
  const error = codedError(Error, 'ERR_SQLITE_ERROR', message);
  error.errcode = code;
  // An extended code has the plain one in its lowest byte.
  error.errstr = DESCRIPTIONS[code & 0xff] ?? 'unknown error';
  return error;
}

const invalidState = (message) => codedError(Error, 'ERR_INVALID_STATE', message);
const wrongType = (message) => codedError(TypeError, 'ERR_INVALID_ARG_TYPE', message);

function check(isRight, name, expected) {
  if (!isRight) throw wrongType(`The "${name}" argument must be ${expected}.`);
}

const checkText = (value, name) => check(typeof value === 'string', name, 'a string');
const checkFlag = (value, name) => check(typeof value === 'boolean', name, 'a boolean');
const isObject = (value) => (typeof value === 'object' && value !== null) || typeof value === 'function';

/** An option that is a boolean, or what it is when it's left out. */
function flagOf(options, name, otherwise) {
  const value = options[name];
  if (value === undefined) return otherwise;
  checkFlag(value, `options.${name}`);
  return value;
}

const MOST = 2n ** 63n;
const isInRange = (value) => value >= -MOST && value < MOST;

/** The Number for an integer of a database. */
function toNumber(value) {
  if (value >= Number.MIN_SAFE_INTEGER && value <= Number.MAX_SAFE_INTEGER) return Number(value);
  const message = `Value is too large to be represented as a JavaScript number: ${value}`;
  throw codedError(RangeError, 'ERR_OUT_OF_RANGE', message);
}

/** By number: the functions and aggregates that programs gave to databases. */
const defined = new Map();
let lastDefined = 0;
const FAILED = Symbol('failed');
/** What a function of the program threw in SQL, until the operation that ran it returns. */
let thrown;

const CALL = 0;
const BEGIN = 1;
const STEP = 2;

/** What a function of the program returns, as SQL has it. */
function toResult(value) {
  switch (typeof value) {
    case 'number':
    case 'string':
      return value;
    case 'undefined':
      return null;
    case 'bigint':
      if (isInRange(value)) return value;
      throw sqliteError(ERROR, 'BigInt value is too large for SQLite');
    default:
      if (value === null || ArrayBuffer.isView(value)) return value;
      if (value instanceof Promise) {
        throw sqliteError(ERROR, 'Asynchronous user-defined functions are not supported');
      }
      throw sqliteError(ERROR, 'Returned JavaScript value cannot be converted to a SQLite value');
  }
}

set_caller((action, id, state, values) => {
  try {
    const { useBigInts, run, aggregate } = defined.get(id);
    if (!useBigInts) {
      for (let index = 0; index < values.length; index++) {
        if (typeof values[index] === 'bigint') values[index] = toNumber(values[index]);
      }
    }
    if (action === CALL) return toResult(run(...values));
    const { start, step, result, states } = aggregate;
    if (action === BEGIN) {
      aggregate.last += 1;
      states.set(aggregate.last, typeof start === 'function' ? start() : start);
      return aggregate.last;
    }
    if (action === STEP) {
      states.set(state, step(states.get(state), ...values));
      return null;
    }
    const value = states.get(state);
    states.delete(state);
    return toResult(result === undefined ? value : result(value));
  } catch (error) {
    thrown ??= { error };
    return FAILED;
  }
});

/** How Turso says that a function of the program can't be one of a window. */
const IN_WINDOW = /is an extension aggregate and cannot be used as a window function$/;

/** Throws the error that a native operation returns. */
function checked(result) {
  if (thrown !== undefined) {
    const { error } = thrown;
    thrown = undefined;
    throw error;
  }
  if (typeof result !== 'string') return result;
  const end = result.indexOf(' ');
  const message = result.slice(end + 1);
  throw sqliteError(Number(result.slice(0, end)), message.replace(IN_WINDOW, 'may not be used as a window function'));
}

/** The path in a `file:` URL, and what its query says of how to open it. */
function readUrl(text) {
  const [, path, query = ''] = /^file:(?:\/\/[^/?#]*)?([^?#]*)(?:\?([^#]*))?/.exec(text);
  const { mode } = Object.fromEntries(query.split('&').map((pair) => pair.split('=').map(decodeURIComponent)));
  if (mode !== undefined && !['ro', 'rw', 'rwc', 'memory'].includes(mode)) {
    throw sqliteError(ERROR, `no such access mode: ${mode}`);
  }
  return { path: mode === 'memory' ? ':memory:' : decodeURIComponent(path), mode };
}

/** What a path, its bytes or a URL says to open. */
function readPath(value, name) {
  let text = value;
  if (value instanceof Uint8Array) text = new TextDecoder().decode(value);
  else if (typeof value?.href === 'string') {
    text = value.href;
    if (!text.startsWith('file:')) {
      throw codedError(TypeError, 'ERR_INVALID_URL_SCHEME', 'The URL must be of scheme file:');
    }
  }
  const isRight = typeof text === 'string' && !text.includes('\0');
  check(isRight, name, 'a string, Uint8Array, or URL without null bytes');
  return text.startsWith('file:') ? readUrl(text) : { path: text };
}

/** What only this module may make. */
const OWN = Symbol('own');
/** The native database of a `DatabaseSync`, for `backup`. */
let nativeOf;

export class StatementSync {
  #native;
  #isOpen;
  #changes;
  #names;
  #parameters;
  #bare;
  #hasBareNames;
  #hasUnknownNames;
  #hasBigInts;
  #hasArrays;

  constructor(own, native, isOpen, changes, sql, settings) {
    if (own !== OWN) throw codedError(Error, 'ERR_ILLEGAL_CONSTRUCTOR', 'Illegal constructor');
    this.#native = native;
    this.#isOpen = isOpen;
    this.#changes = changes;
    this.#hasBareNames = settings.hasBareNames;
    this.#hasUnknownNames = settings.hasUnknownNames;
    this.#hasBigInts = settings.hasBigInts;
    this.#hasArrays = settings.hasArrays;
    Object.defineProperties(this, {
      sourceSQL: { get: () => (this.#check(), sql), enumerable: true },
      expandedSQL: { get: () => (this.#check(), this.#native(EXPAND)), enumerable: true },
    });
  }

  #check() {
    if (!this.#isOpen()) throw invalidState('statement has been finalized');
  }

  /** The number of each parameter with a name, by the name without what it starts with. */
  #readBareNames() {
    const bareNames = new Map();
    for (const [index, name] of this.#parameters.entries()) {
      if (name === null) continue;
      const bare = name.slice(1);
      const other = this.#parameters[bareNames.get(bare)];
      if (other !== undefined && other !== name) {
        const names = `conflicting names '${other}' and '${name}'`;
        throw invalidState(`Cannot create bare named parameter '${bare}' because of ${names}.`);
      }
      bareNames.set(bare, index);
    }
    return bareNames;
  }

  #bindOne(index, value) {
    if (typeof value === 'bigint') {
      if (!isInRange(value)) {
        throw codedError(TypeError, 'ERR_INVALID_ARG_VALUE', 'BigInt value is too large to bind.');
      }
    } else if (!(['number', 'string'].includes(typeof value) || value === null || ArrayBuffer.isView(value))) {
      throw wrongType(`Provided value cannot be bound to SQLite parameter ${index + 1}.`);
    }
    if (index >= this.#parameters.length) throw sqliteError(RANGE);
    checked(this.#native(BIND, index + 1, value));
  }

  /** Begins again with the arguments of a call. */
  #bind(values) {
    this.#check();
    checked(this.#native(RESET));
    checked(this.#native(CLEAR));
    this.#parameters ??= checked(this.#native(PARAMETERS));
    let first = 0;
    if (isObject(values[0]) && !ArrayBuffer.isView(values[0])) {
      first = 1;
      const named = values[0];
      if (this.#hasBareNames) this.#bare ??= this.#readBareNames();
      for (const key of Object.keys(named)) {
        let index = this.#parameters.indexOf(key);
        if (index < 0 && this.#hasBareNames) index = this.#bare.get(key) ?? -1;
        if (index >= 0) this.#bindOne(index, named[key]);
        else if (!this.#hasUnknownNames) throw invalidState(`Unknown named parameter '${key}'`);
      }
    }
    let index = 0;
    for (const value of values.slice(first)) {
      while (this.#parameters[index]?.startsWith('?') === false) index += 1;
      this.#bindOne(index, value);
      index += 1;
    }
  }

  /** The names of the columns, which a change of a table can change. */
  #readNames() {
    if (!this.#hasArrays) this.#names = checked(this.#native(NAMES));
  }

  #toRow(values) {
    if (!this.#hasBigInts) {
      for (const value of values) if (typeof value === 'bigint') toNumber(value);
    }
    if (this.#hasArrays) return values;
    const row = { __proto__: null };
    for (let index = 0; index < values.length; index++) row[this.#names[index]] = values[index];
    return row;
  }

  all(...values) {
    this.#bind(values);
    const rows = checked(this.#native(ALL, this.#hasBigInts));
    this.#readNames();
    for (let index = 0; index < rows.length; index++) rows[index] = this.#toRow(rows[index]);
    checked(this.#native(RESET));
    return rows;
  }

  get(...values) {
    this.#bind(values);
    const row = checked(this.#native(NEXT, this.#hasBigInts));
    if (row !== undefined) this.#readNames();
    checked(this.#native(RESET));
    return row && this.#toRow(row);
  }

  run(...values) {
    this.#bind(values);
    checked(this.#native(RUN));
    checked(this.#native(RESET));
    const [changes, lastInsertRowid] = this.#changes(this.#hasBigInts);
    if (!this.#hasBigInts) {
      toNumber(lastInsertRowid);
      toNumber(changes);
    }
    return { lastInsertRowid, changes };
  }

  iterate(...values) {
    this.#bind(values);
    let isFirst = true;
    const next = () => {
      this.#check();
      const row = checked(this.#native(NEXT, this.#hasBigInts));
      if (row === undefined) checked(this.#native(RESET));
      else if (isFirst) this.#readNames();
      isFirst = false;
      return row && this.#toRow(row);
    };
    const stop = () => {
      this.#check();
      checked(this.#native(RESET));
    };
    return new StatementSyncIterator(OWN, next, stop);
  }

  columns() {
    this.#check();
    const parts = checked(this.#native(COLUMNS));
    const columns = [];
    for (let index = 0; index < parts.length; index += 5) {
      const [name, column, table, type, database] = parts.slice(index, index + 5);
      columns.push({ __proto__: null, column, database, name, table, type });
    }
    return columns;
  }

  setAllowBareNamedParameters(isAllowed) {
    this.#check();
    checkFlag(isAllowed, 'allowBareNamedParameters');
    this.#hasBareNames = isAllowed;
  }

  setAllowUnknownNamedParameters(isAllowed) {
    this.#check();
    checkFlag(isAllowed, 'enabled');
    this.#hasUnknownNames = isAllowed;
  }

  setReadBigInts(isBig) {
    this.#check();
    checkFlag(isBig, 'readBigInts');
    this.#hasBigInts = isBig;
  }

  setReturnArrays(isArray) {
    this.#check();
    checkFlag(isArray, 'returnArrays');
    this.#hasArrays = isArray;
  }
}

class StatementSyncIterator extends Iterator {
  #next;
  #stop;
  #isDone = false;

  constructor(own, next, stop) {
    if (own !== OWN) throw codedError(Error, 'ERR_ILLEGAL_CONSTRUCTOR', 'Illegal constructor');
    super();
    this.#next = next;
    this.#stop = stop;
  }

  next() {
    const value = this.#isDone ? undefined : this.#next();
    this.#isDone = value === undefined;
    return { __proto__: null, done: this.#isDone, value: value ?? null };
  }

  return() {
    this.#stop();
    this.#isDone = true;
    return { __proto__: null, done: true, value: null };
  }
}

export class DatabaseSync {
  #native;
  #place;
  #settings;
  #defined = [];
  /** The names of the functions that the program defined. */
  #names = new Set();
  #allowsExtensions;

  static {
    nativeOf = (value) => {
      check(isObject(value) && #native in value, 'sourceDb', 'an object');
      return value.#opened();
    };
  }

  constructor(path, options) {
    this.#place = readPath(path, 'path');
    if (options !== undefined) check(isObject(options), 'options', 'an object');
    const given = options ?? {};
    const isOpen = flagOf(given, 'open', true);
    const isReadOnly = flagOf(given, 'readOnly', false);
    const hasForeignKeys = flagOf(given, 'enableForeignKeyConstraints', true);
    const hasDoubleQuotedStrings = flagOf(given, 'enableDoubleQuotedStringLiterals', false);
    this.#allowsExtensions = flagOf(given, 'allowExtension', false);
    const { timeout } = given;
    if (timeout !== undefined) check(Number.isInteger(timeout), 'options.timeout', 'an integer');
    this.#settings = {
      isReadOnly,
      hasForeignKeys,
      hasDoubleQuotedStrings,
      timeout: Math.max(timeout ?? 0, 0),
      hasBigInts: flagOf(given, 'readBigInts', false),
      hasArrays: flagOf(given, 'returnArrays', false),
      hasBareNames: flagOf(given, 'allowBareNamedParameters', true),
      hasUnknownNames: flagOf(given, 'allowUnknownNamedParameters', false),
    };
    Object.defineProperties(this, {
      isOpen: { get: () => this.#native !== undefined, enumerable: true },
      isTransaction: { get: () => this.#opened()(IS_IN_TRANSACTION), enumerable: true },
    });
    this[Symbol.for('sqlite-type')] = 'node:sqlite';
    if (isOpen) this.open();
  }

  #opened() {
    if (this.#native === undefined) throw invalidState('database is not open');
    return this.#native;
  }

  open() {
    if (this.#native !== undefined) throw invalidState('database is already open');
    const { path, mode } = this.#place;
    const { isReadOnly, timeout, hasForeignKeys, hasDoubleQuotedStrings } = this.#settings;
    const isFixed = isReadOnly || mode === 'ro';
    const creates = !isFixed && mode !== 'rw';
    this.#native = checked(nativeOpen(path, isFixed, creates, timeout, hasForeignKeys, hasDoubleQuotedStrings));
  }

  close() {
    const native = this.#opened();
    this.#native = undefined;
    for (const id of this.#defined.splice(0)) defined.delete(id);
    checked(native(CLOSE));
  }

  /** Does something with SQL. This knows two mistakes better than Turso does. */
  #compile(operation, sql) {
    try {
      return checked(this.#native(operation, sql));
    } catch (error) {
      const [, kind, name] = /^no such (function|column): (.*)$/.exec(error?.message) ?? [];
      if (kind === 'function' && this.#names.has(name.toLowerCase())) {
        throw sqliteError(ERROR, `wrong number of arguments to function ${name}()`);
      }
      if (kind === 'column' && sql.includes(`"${name}"`)) {
        const hint = 'should this be a string literal in single-quotes?';
        throw sqliteError(ERROR, `no such column: "${name}" - ${hint}`);
      }
      throw error;
    }
  }

  prepare(sql) {
    const native = this.#opened();
    checkText(sql, 'sql');
    const statement = this.#compile(PREPARE, sql);
    const isOpen = () => statement !== undefined && this.#native === native;
    return new StatementSync(OWN, statement, isOpen, (isBig) => native(CHANGES, isBig), sql, this.#settings);
  }

  exec(sql) {
    this.#opened();
    checkText(sql, 'sql');
    this.#compile(EXECUTE, sql);
  }

  location(dbName) {
    const native = this.#opened();
    if (dbName !== undefined) checkText(dbName, 'dbName');
    const path = native(LOCATE, dbName ?? 'main');
    return path === undefined || path === '' || path === ':memory:' ? null : path;
  }

  #define(operation, name, arity, isDeterministic, entry) {
    lastDefined += 1;
    defined.set(lastDefined, entry);
    this.#names.add(name.toLowerCase());
    this.#defined.push(lastDefined);
    checked(this.#native(operation, name, arity + 1, isDeterministic, lastDefined));
  }

  function(name, ...rest) {
    this.#opened();
    checkText(name, 'name');
    const [options, run] = rest.length < 2 ? [{}, rest[0]] : rest;
    check(isObject(options), 'options', 'an object');
    const useBigInts = flagOf(options, 'useBigIntArguments', false);
    const isVariadic = flagOf(options, 'varargs', false);
    const isDeterministic = flagOf(options, 'deterministic', false);
    flagOf(options, 'directOnly', false);
    check(typeof run === 'function', 'function', 'a function');
    this.#define(DEFINE, name, isVariadic ? -1 : run.length, isDeterministic, { useBigInts, run });
  }

  aggregate(name, options) {
    this.#opened();
    const { start, step, result, inverse } = options;
    checkText(name, 'name');
    check(start !== undefined, 'options.start', 'a function or a primitive value');
    check(typeof step === 'function', 'options.step', 'a function');
    const useBigInts = flagOf(options, 'useBigIntArguments', false);
    const isVariadic = flagOf(options, 'varargs', false);
    flagOf(options, 'directOnly', false);
    if (inverse !== undefined) check(typeof inverse === 'function', 'options.inverse', 'a function');
    if (isVariadic) throw sqliteError(ERROR, "Compiled programs don't have aggregates with varargs");
    const states = new Map();
    const end = typeof result === 'function' ? result : undefined;
    const arity = Math.max(step.length - 1, (inverse?.length ?? 0) - 1, 0);
    this.#define(DEFINE_AGGREGATE, name, arity, false, {
      useBigInts,
      aggregate: { start, step, result: end, states, last: 0 },
    });
  }

  createSession() {
    this.#opened();
    throw sqliteError(ERROR, "Compiled programs don't have sessions of SQLite");
  }

  applyChangeset() {
    this.#opened();
    throw sqliteError(ERROR, "Compiled programs don't have changesets of SQLite");
  }

  enableLoadExtension(allow) {
    this.#opened();
    checkFlag(allow, 'allow');
    if (allow && !this.#allowsExtensions) {
      throw invalidState('Cannot enable extension loading because it was disabled at database creation.');
    }
  }

  loadExtension(path) {
    this.#opened();
    if (!this.#allowsExtensions) throw invalidState('extension loading is not allowed');
    checkText(path, 'path');
    throw sqliteError(ERROR, "Compiled programs can't load extensions of SQLite");
  }

  [Symbol.dispose]() {
    if (this.#native !== undefined) this.close();
  }
}

const nextTurn = () => new Promise((resolve) => setImmediate(resolve));

/** Copies some pages in each turn, and all of them again if the database changes meanwhile. */
async function copy(sourceDb, path, rate, progress) {
  let state;
  let total = 0;
  let first = 1;
  do {
    await nextTurn();
    const native = nativeOf(sourceDb);
    const now = native(STATE);
    if (state !== now) {
      state = now;
      first = 1;
      [total] = checked(checked(native(PREPARE, 'PRAGMA page_count'))(NEXT, false));
    }
    const count = Math.min(rate > 0 ? rate : total, total - first + 1);
    checked(native(COPY, path, first, count));
    first += count;
    const remainingPages = total - first + 1;
    if (remainingPages > 0) progress?.({ totalPages: total, remainingPages });
  } while (first <= total);
  return total;
}

export function backup(sourceDb, path, options) {
  nativeOf(sourceDb);
  const isPath = typeof path === 'string' || path instanceof Uint8Array || isObject(path);
  check(isPath, 'destination', 'a string');
  const { path: destination } = readPath(path, 'destination');
  if (options !== undefined) check(isObject(options), 'options', 'an object');
  const { rate, source, target, progress } = options ?? {};
  if (rate !== undefined) check(Number.isInteger(rate), 'options.rate', 'an integer');
  if (source !== undefined) checkText(source, 'options.source');
  if (target !== undefined) checkText(target, 'options.target');
  if (progress !== undefined) check(typeof progress === 'function', 'options.progress', 'a function');
  for (const name of [source, target]) {
    if (name !== undefined && name !== 'main') return Promise.reject(sqliteError(ERROR, `unknown database ${name}`));
  }
  return copy(sourceDb, destination, rate ?? 100, progress);
}

export default { DatabaseSync, StatementSync, constants, backup };
