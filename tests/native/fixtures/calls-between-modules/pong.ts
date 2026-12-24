import { ping } from './ping.js';

export function pong(depth: number): string {
  return depth === 0 ? 'pong' : ping(depth - 1);
}
