// Emitters that send objects and primitive values to listeners, which declare only their own.

type Listener = (event: any) => void;

class Emitter<Events extends Record<string, unknown>> {
  private listeners = new Map<keyof Events, Listener[]>();

  on<K extends keyof Events>(name: K, listener: (event: Events[K]) => void): () => void {
    const list = this.listeners.get(name) ?? [];
    list.push(listener);
    this.listeners.set(name, list);
    return () => {
      this.listeners.set(name, list.filter((it) => it !== listener));
    };
  }

  emit<K extends keyof Events>(name: K, event: Events[K]): void {
    for (const listener of this.listeners.get(name) ?? []) listener(event);
  }
}

interface Move {
  piece: string;
  steps: number;
  from?: string;
  length: number;
}

interface Events extends Record<string, unknown> {
  move: Move;
  maybe: Move | null | undefined;
  either: Move | string;
  name: string;
  score: number;
  done: boolean;
  rest: string | undefined;
}

const log: unknown[] = [];

function listen(bus: Emitter<Events>): (() => void)[] {
  let total = 0;
  return [
    bus.on('move', ({ piece, steps }) => log.push(piece, steps)),
    bus.on('move', ({ from = 'start', length }) => log.push(from, length)),
    bus.on('move', ({ length }) => log.push(length)),
    bus.on('move', (move) => {
      total += move.steps;
      log.push(total, move.from ?? 'none');
    }),
    bus.on('move', (move) => {
      // Assigned, and used by another function later.
      const later = () => move.piece;
      move = { piece: `${move.piece}!`, steps: move.steps + 1, length: 0 };
      log.push(later(), move.steps);
    }),
    bus.on('move', (it: { length: number }) => log.push(it.length)),
    bus.on('maybe', (move) => log.push(move === null ? 'null' : (move?.piece ?? 'undefined'))),
    bus.on('either', (it) => log.push(typeof it === 'string' ? it.toUpperCase() : it.piece)),
    bus.on('name', (name) => log.push(name.length, name)),
    bus.on('name', ({ length }) => log.push(length)),
    bus.on('name', (name) => {
      name += '?';
      log.push(name);
    }),
    bus.on('score', (score) => {
      total += score;
      log.push(total, score.toFixed(1));
    }),
    bus.on('done', (done) => log.push(done ? 'done' : 'not done')),
    bus.on('rest', (rest) => log.push(rest ?? 'nothing')),
    bus.on('rest', (rest = 'default') => log.push(rest)),
  ];
}

export function main(): void {
  const bus = new Emitter<Events>();
  const stop = listen(bus);
  for (let round = 0; round < 2; round++) {
    bus.emit('move', { piece: 'king', steps: round, length: 7 });
    bus.emit('move', { piece: 'queen', steps: 3, from: 'd1', length: 9 });
    bus.emit('maybe', { piece: 'pawn', steps: 1, length: 1 });
    bus.emit('maybe', null);
    bus.emit('maybe', undefined);
    bus.emit('either', 'text');
    bus.emit('either', { piece: 'rook', steps: 1, length: 1 });
    bus.emit('name', 'Ada');
    bus.emit('name', '');
    bus.emit('score', 2.5);
    bus.emit('done', round > 0);
    bus.emit('rest', undefined);
    bus.emit('rest', 'more');
    console.log(log.splice(0).join(' '));
    stop[round]();
  }

  // Nothing says what these are.
  const loose: Listener[] = [];
  loose.push((it) => log.push(it.piece ?? it.length));
  loose.push(({ piece }) => log.push(piece));
  for (const it of loose) {
    it({ piece: 'knight', steps: 2, length: 3 });
    it('four');
  }
  console.log(log.join(' '));
}
