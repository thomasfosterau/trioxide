// `fs.glob`: the files whose paths match patterns.

import {
  checkObject,
  checkString,
  invalidArgumentType,
} from 'internal/errors';
import { isUrl, pathOf } from 'internal/file_url';
import { lstat, readdir, runPromise, runSync } from 'internal/fs/operations';
import { Dirent, constants } from 'internal/fs/stats';
import { provide } from 'internal/optional';
import { compile_glob, matches_glob, parse_glob } from 'native:glob';
import { basename, dirname, join, resolve } from 'path';

/** `**` as a part of a pattern. The others are strings and regular expressions. */
const GLOBSTAR = null;

const matchesPart = (part, name) =>
  typeof part === 'string' ? part === name : name !== '.' && name !== '..' && part.test(name);

const TYPES = [
  ['isDirectory', constants.UV_DIRENT_DIR],
  ['isFile', constants.UV_DIRENT_FILE],
  ['isSymbolicLink', constants.UV_DIRENT_LINK],
  ['isFIFO', constants.UV_DIRENT_FIFO],
  ['isSocket', constants.UV_DIRENT_SOCKET],
  ['isCharacterDevice', constants.UV_DIRENT_CHAR],
  ['isBlockDevice', constants.UV_DIRENT_BLOCK],
];

function direntOf(path, stats) {
  const [, type] = TYPES.find(([name]) => stats[name]());
  return new Dirent(basename(path), type, dirname(path));
}

const isInPlace = (part) => part === '' || part === '.' || part === '..';

class Glob {
  #root;
  #exclude;
  #excluded = [];
  #withFileTypes;
  #globs;
  /** The paths found already, and what was looked for in each directory already. */
  #found = new Set();
  #seen = new Set();
  /** The directories to look in, with the places in the patterns that got there. */
  #queue = [];

  constructor(pattern, options = {}) {
    checkObject(options, 'options');
    const { cwd, exclude, withFileTypes } = options;
    this.#root = isUrl(cwd) ? pathOf(cwd) : (cwd ?? '.');
    this.#withFileTypes = Boolean(withFileTypes);
    if (Array.isArray(exclude)) {
      exclude.forEach((own, i) => {
        if (typeof own !== 'string') throw invalidArgumentType(`options.exclude[${i}]`, 'of type string', own);
      });
      this.#excluded = exclude.map((own) => compile_glob(resolve(this.#root, own)));
    } else if (typeof exclude === 'function') {
      this.#exclude = exclude;
    } else if (exclude != null) {
      throw invalidArgumentType('options.exclude', 'of type function or string[]', exclude);
    }
    if (typeof pattern === 'object') {
      if (!Array.isArray(pattern)) throw invalidArgumentType('patterns', 'an instance of Array', pattern);
      pattern.forEach((own, i) => checkString(own, `patterns[${i}]`));
    } else {
      checkString(pattern, 'patterns');
    }
    this.#globs = [pattern].flat().flatMap((own) => parse_glob(own));
  }

  #isExcluded(path) {
    if (this.#excluded.length === 0) return false;
    const full = resolve(this.#root, path);
    return this.#excluded.some((own) => matches_glob(full, own) || matches_glob(`${full}/`, own));
  }

  /** What there is at a path. */
  *#look(path) {
    const full = resolve(this.#root, path);
    try {
      return direntOf(full, yield { operation: lstat(full) });
    } catch {
      return undefined;
    }
  }

  *#list(path) {
    const options = { withFileTypes: true };
    try {
      return yield { operation: readdir(resolve(this.#root, path), options) };
    } catch {
      return [];
    }
  }

  *#result(path, entry) {
    if (this.#found.has(path) || this.#isExcluded(path)) return;
    this.#found.add(path);
    if (!this.#withFileTypes) {
      yield { result: path };
      return;
    }
    const own = entry ?? (yield* this.#look(path));
    if (own) yield { result: own };
  }

  #enter(directories, path, entry, parts, places) {
    if (this.#isExcluded(path)) return;
    if (this.#exclude?.(this.#withFileTypes ? entry : path)) return;
    directories.push({ path, entry, parts, places });
  }

  *run() {
    const entry = this.#withFileTypes ? yield* this.#look('.') : undefined;
    this.#queue = this.#globs.map((parts) => ({ path: '.', entry, parts, places: [0] })).reverse();
    while (this.#queue.length > 0) {
      const directories = [];
      yield* this.#search(this.#queue.pop(), directories);
      this.#queue.push(...directories);
    }
  }

  /** Looks in a directory for what each place of the pattern wants next. */
  *#search({ path, entry, parts, places }, directories) {
    const last = parts.length - 1;
    const wanted = new Set();
    const waiting = [...places];
    for (let place = waiting.shift(); place !== undefined; place = waiting.shift()) {
      const key = JSON.stringify([path, this.#globs.indexOf(parts), place]);
      if (this.#seen.has(key)) continue;
      this.#seen.add(key);
      const part = parts[place];
      if (part === GLOBSTAR) {
        wanted.add(place);
        // It also stands for no directory at all.
        if (place === last) {
          if (path !== '.' || parts[0] === '.' || last === 0) yield* this.#result(path, entry);
        } else if (parts[place + 1] === GLOBSTAR || isInPlace(parts[place + 1])) {
          waiting.push(place + 1);
        }
      } else if (part === '' && place === last && last > 0) {
        yield* this.#result(path === '/' ? path : join(path, ''), entry);
      } else if (isInPlace(part)) {
        // By themselves they find nothing.
        if (last === 0) continue;
        const own = part === '' ? '/' : join(path, part);
        if (place === last) {
          const there = yield* this.#look(own);
          if (there) yield* this.#result(own, there);
        } else if (part === '.') {
          waiting.push(place + 1);
        } else {
          const there = this.#exclude && this.#withFileTypes ? yield* this.#look(own) : undefined;
          this.#enter(directories, own, there, parts, [place + 1]);
        }
      } else {
        wanted.add(place);
      }
    }
    if (wanted.size === 0) return;

    const [only] = wanted;
    let entries;
    if (wanted.size === 1 && typeof parts[only] === 'string') {
      const there = yield* this.#look(join(path, parts[only]));
      entries = there ? [there] : [];
    } else {
      entries = yield* this.#list(path);
    }
    for (const own of entries) {
      const next = new Set();
      const ownPath = join(path, own.name);
      for (const place of wanted) {
        for (const found of this.#advance(parts, place, own)) {
          if (found > last) yield* this.#result(ownPath, own);
          else next.add(found);
        }
      }
      if (next.size > 0) this.#enter(directories, ownPath, own, parts, [...next]);
    }
  }

  /** The places that a pattern is at after an entry of a directory. */
  #advance(parts, place, entry) {
    const part = parts[place];
    const last = parts.length - 1;
    const isDirectory = entry.isDirectory();
    if (part !== GLOBSTAR) {
      if (!matchesPart(part, entry.name)) return [];
      if (place === last) return [last + 1];
      // Only what names a link follows it.
      return isDirectory || (typeof part === 'string' && entry.isSymbolicLink()) ? [place + 1] : [];
    }
    const next = parts[place + 1];
    const isWanted = place < last && !isInPlace(next) && matchesPart(next, entry.name);
    if (entry.name.startsWith('.') && !isWanted) return [];
    if (this.#exclude?.(this.#withFileTypes ? entry : entry.name)) return [];
    const places = isDirectory ? [place] : [];
    if (place === last) places.push(last + 1);
    else if (isWanted) places.push(...this.#advance(parts, place + 1, entry));
    return places;
  }
}

function* resultsNow(steps) {
  let step = steps.next();
  while (!step.done) {
    if ('result' in step.value) {
      yield step.value.result;
      step = steps.next();
      continue;
    }
    let value;
    try {
      value = runSync(step.value.operation);
    } catch (error) {
      step = steps.throw(error);
      continue;
    }
    step = steps.next(value);
  }
}

async function* resultsLater(steps) {
  let step = steps.next();
  while (!step.done) {
    if ('result' in step.value) {
      yield step.value.result;
      step = steps.next();
      continue;
    }
    let value;
    try {
      value = await runPromise(step.value.operation);
    } catch (error) {
      step = steps.throw(error);
      continue;
    }
    step = steps.next(value);
  }
}

const globSync = (pattern, options) => [...resultsNow(new Glob(pattern, options).run())];

async function* glob(pattern, options) {
  yield* resultsLater(new Glob(pattern, options).run());
}

provide('glob', { glob, globSync });
