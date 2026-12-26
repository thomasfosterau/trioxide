import * as squares from './squares.js';

export function half(side: number): number {
  return side > 20 ? squares.size({ side: side / 4 }) : side / 2;
}
