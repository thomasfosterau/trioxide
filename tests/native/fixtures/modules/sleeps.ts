import { log } from './log.js';
log.push('sleeps');
await new Promise((resolve) => setTimeout(resolve, 5));
log.push('slept');
