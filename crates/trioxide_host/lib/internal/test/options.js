// The flags for tests. Node takes them from its command line and from NODE_OPTIONS, and a compiled
// program only from the latter, as its command line is its own.

import { WriteStream } from 'internal/fs/streams';
import { codedError, invalidArgumentValue } from 'internal/errors';
import { dot } from 'internal/test/reporters/dot';
import { junit } from 'internal/test/reporters/junit';
import { LcovReporter } from 'internal/test/reporters/lcov';
import { SpecReporter } from 'internal/test/reporters/spec';
import { tap } from 'internal/test/reporters/tap';
import process from 'process';
import { PassThrough, Readable } from 'stream';

const REPORTERS = {
  __proto__: null,
  spec: () => new SpecReporter(),
  dot: () => dot,
  tap: () => tap,
  junit: () => junit,
  lcov: () => new LcovReporter(),
};
const SWITCHES = ['--test-only', '--test-update-snapshots', '--test-force-exit'];
const LISTS = ['--test-name-pattern', '--test-skip-pattern', '--test-reporter', '--test-reporter-destination'];

/** The words of NODE_OPTIONS, which may be in double quotes. */
function words(text) {
  const found = text.match(/(?:"(?:\\[^]|[^"\\])*"|[^ "])+/g) ?? [];
  return found.map((word) => word.replace(/"((?:\\[^]|[^"\\])*)"/g, (_, inner) => inner.replace(/\\([^])/g, '$1')));
}

function readFlags() {
  const flags = { __proto__: null };
  for (const name of LISTS) flags[name] = [];
  const rest = words(process.env.NODE_OPTIONS ?? '');
  while (rest.length > 0) {
    const [word] = rest.splice(0, 1);
    const [, name, value] = /^([^=]*)(?:=([^]*))?$/.exec(word);
    if (SWITCHES.includes(name)) flags[name] = true;
    else if (LISTS.includes(name)) {
      if (value === undefined && rest.length === 0) {
        throw codedError(Error, 'ERR_INVALID_ARG_VALUE', `${name} requires an argument`);
      }
      flags[name].push(value ?? rest.shift());
    }
  }
  return flags;
}

function toPattern(text, name) {
  const [, source = text, flags = ''] = /^\/(.*)\/([a-z]*)$/.exec(text) ?? [];
  try {
    return new RegExp(source, flags);
  } catch (error) {
    const reason = error?.message ? ` ${error.message}` : '';
    throw invalidArgumentValue(name, text, `is an invalid regular expression.${reason}`);
  }
}

function destinationOf(name) {
  if (name === 'stdout') return process.stdout;
  if (name === 'stderr') return process.stderr;
  return new WriteStream(name, { flush: true });
}

/**
 * `stream.compose`, as far as reporters need it. Each function gets a stream of its own, as one that is
 * read twice gives each reader only some of the events.
 */
function through(source, reporter) {
  if (typeof reporter !== 'function') return source.pipe(reporter);
  return Readable.from(reporter(source.pipe(new PassThrough({ objectMode: true }))));
}

export function readOptions() {
  const flags = readFlags();
  const patterns = (name) => (flags[name].length > 0 ? flags[name].map((text) => toPattern(text, name)) : null);
  let reporters = flags['--test-reporter'];
  let destinations = flags['--test-reporter-destination'];
  if (process.env.NODE_TEST_CONTEXT === 'child') {
    reporters = ['tap'];
    destinations = ['stdout'];
  } else {
    if (reporters.length === 0 && destinations.length === 0) reporters = [process.stdout.isTTY ? 'spec' : 'tap'];
    if (reporters.length === 1 && destinations.length === 0) destinations = ['stdout'];
  }
  if (reporters.length !== destinations.length) {
    throw invalidArgumentValue(
      '--test-reporter',
      reporters,
      "must match the number of specified '--test-reporter-destination'",
    );
  }
  return {
    only: flags['--test-only'] ?? false,
    updateSnapshots: flags['--test-update-snapshots'] ?? false,
    forceExit: flags['--test-force-exit'] ?? false,
    testNamePatterns: patterns('--test-name-pattern'),
    testSkipPatterns: patterns('--test-skip-pattern'),
    destinations: [],
    async setup(source) {
      const made = reporters.map((name, index) => {
        if (!(name in REPORTERS)) {
          throw invalidArgumentValue('Reporter', name, "is not one of Node's, which are all that compiled programs have");
        }
        return { reporter: REPORTERS[name](), destination: destinationOf(destinations[index]) };
      });
      for (const { reporter, destination } of made) {
        through(source, reporter).pipe(destination);
        this.destinations.push(destination);
      }
    },
  };
}
