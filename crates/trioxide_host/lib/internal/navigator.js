// `navigator`, with the values Node gives it.

import { illegalConstructor, defineGlobals } from 'internal/streams/common';
import { define_global } from 'native:global';
import { architecture, available_parallelism, default_language } from 'native:messaging';

const INTERNAL = Symbol('internal');

const ARCHITECTURES = {
  linux: { ia32: 'i686', x64: 'x86_64' },
  freebsd: { ia32: 'i386', x64: 'amd64' },
  openbsd: { ia32: 'i386', x64: 'amd64' },
};
const SYSTEMS = { linux: 'Linux', freebsd: 'FreeBSD', openbsd: 'OpenBSD' };

function platformName() {
  const { platform } = process;
  // Browsers say these on any processor.
  if (platform === 'darwin') return 'MacIntel';
  if (platform === 'win32') return 'Win32';
  const name = architecture();
  return `${SYSTEMS[platform] ?? platform} ${ARCHITECTURES[platform]?.[name] ?? name}`;
}

export class Navigator {
  #parallelism = available_parallelism();
  #languages;
  #platform = platformName();
  #userAgent = 'Node.js/22';

  constructor() {
    if (arguments[0] !== INTERNAL) throw illegalConstructor();
  }

  get hardwareConcurrency() {
    return this.#parallelism;
  }

  get language() {
    return default_language();
  }

  get languages() {
    this.#languages ??= Object.freeze([this.language]);
    return this.#languages;
  }

  get userAgent() {
    return this.#userAgent;
  }

  get platform() {
    return this.#platform;
  }
}
for (const name of ['hardwareConcurrency', 'language', 'languages', 'userAgent', 'platform']) {
  Object.defineProperty(Navigator.prototype, name, { enumerable: true });
}

defineGlobals({ Navigator });
define_global('navigator', new Navigator(INTERNAL), true);
