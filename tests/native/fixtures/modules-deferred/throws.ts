import { log } from './log.js';
log.push('throws');
if (log.length > 0) throw new RangeError('no');
export const value: number = 1;
