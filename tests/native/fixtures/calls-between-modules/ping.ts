import { pong } from './pong.js';

export function ping(depth: number): string {
  return depth === 0 ? 'done' : pong(depth - 1);
}
