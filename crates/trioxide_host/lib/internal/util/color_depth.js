// How many bits of colour a terminal has, by what the environment says of it.

import { checkInteger } from 'internal/errors';
import { forcedDepth } from 'internal/util/colors';

const NONE = 1;
const SOME = 4;
const MANY = 8;
const ALL = 24;

const TERMINALS = { __proto__: null };
for (const name of [
  'eterm', 'cons25', 'console', 'cygwin', 'dtterm', 'gnome', 'hurd', 'jfbterm', 'konsole', 'kterm',
  'mlterm', 'putty', 'st',
]) {
  TERMINALS[name] = SOME;
}
for (const name of ['mosh', 'rxvt-unicode-24bit', 'terminator', 'xterm-kitty']) TERMINALS[name] = ALL;
const LIKE_ANSI = /ansi|color|linux|direct|^con[0-9]*x[0-9]|^rxvt|^screen|^xterm|^vt100|^vt220/;

const SERVICES = {
  APPVEYOR: MANY,
  BUILDKITE: MANY,
  CIRCLECI: ALL,
  DRONE: MANY,
  GITEA_ACTIONS: ALL,
  GITHUB_ACTIONS: ALL,
  GITLAB_CI: MANY,
  TRAVIS: MANY,
};

let hasWarned = false;
function warnOfIgnored(env) {
  const ignored = ['NODE_DISABLE_COLORS', 'NO_COLOR'].filter((name) => env[name] !== undefined);
  if (hasWarned || ignored.length === 0) return;
  hasWarned = true;
  process.emitWarning(`The '${ignored.join("' and '")}' env is ignored due to the 'FORCE_COLOR' env being set.`);
}

function serviceDepth(env) {
  const service = Object.keys(SERVICES).find((name) => Object.hasOwn(env, name));
  if (service !== undefined) return SERVICES[service];
  return env.CI_NAME === 'codeship' ? MANY : NONE;
}

function programDepth(env) {
  switch (env.TERM_PROGRAM) {
    case 'iTerm.app':
      return !env.TERM_PROGRAM_VERSION || /^[0-2]\./.test(env.TERM_PROGRAM_VERSION) ? MANY : ALL;
    case 'HyperTerm':
    case 'MacTerm':
      return ALL;
    case 'Apple_Terminal':
      return MANY;
    default:
      return undefined;
  }
}

export function getColorDepth(env = process.env) {
  const forced = forcedDepth(env);
  if (forced !== undefined) {
    if (forced > NONE) warnOfIgnored(env);
    return forced;
  }
  if (env.NODE_DISABLE_COLORS !== undefined || env.NO_COLOR !== undefined || env.TERM === 'dumb') return NONE;
  // Every Windows that Rust's programs run on.
  if (process.platform === 'win32') return ALL;
  if (env.TMUX) return ALL;
  if (Object.hasOwn(env, 'TF_BUILD') && Object.hasOwn(env, 'AGENT_NAME')) return SOME;
  if (Object.hasOwn(env, 'CI')) return serviceDepth(env);
  if ('TEAMCITY_VERSION' in env) {
    return /^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/.test(env.TEAMCITY_VERSION) ? SOME : NONE;
  }
  const depth = programDepth(env);
  if (depth !== undefined) return depth;
  if (env.COLORTERM === 'truecolor' || env.COLORTERM === '24bit') return ALL;
  if (env.TERM) {
    if (env.TERM.includes('truecolor')) return ALL;
    if (env.TERM.startsWith('xterm-256')) return MANY;
    const name = env.TERM.toLowerCase();
    if (name in TERMINALS) return TERMINALS[name];
    if (LIKE_ANSI.test(name)) return SOME;
  }
  return env.COLORTERM ? SOME : NONE;
}

export function hasColors(count, env) {
  if (env === undefined && (count === undefined || (typeof count === 'object' && count !== null))) {
    return 16 <= 2 ** getColorDepth(count);
  }
  checkInteger(count, 'count', 2);
  return count <= 2 ** getColorDepth(env);
}
