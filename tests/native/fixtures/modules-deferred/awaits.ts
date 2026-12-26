import { log } from './log.js';
log.push('awaits');
await null;
log.push('awaited');
