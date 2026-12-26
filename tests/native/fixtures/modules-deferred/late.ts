import './awaits.js';
import { log } from './log.js';
log.push('late');
export const value: number = 42;
export function fail(): never {
  throw new RangeError('failed');
}
