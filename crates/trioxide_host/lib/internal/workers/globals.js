// The globals of a Cloudflare Worker that other programs don't have, or not like this.

import { global, toProgram } from 'internal/workers/bridge';
import { define_global } from 'native:global';
import { setTimeout } from 'timers/promises';

const CLASSES = [
  'FixedLengthStream', 'HTMLRewriter', 'IdentityTransformStream', 'WebSocket', 'WebSocketPair',
  'WebSocketRequestResponsePair',
];
for (const name of CLASSES) define_global(name, toProgram(global(name)));
define_global('caches', toProgram(global('caches')));
define_global('navigator', toProgram(global('navigator')), true);
define_global('scheduler', { wait: (delay, options) => setTimeout(delay, undefined, options) }, true);
