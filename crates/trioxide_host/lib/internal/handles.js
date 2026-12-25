// Sockets that nothing here uses yet, or any more: they come from another process, or go to one.

import { release } from 'native:held';

export class NativeHandle {
  /** @param {number} id what `native:held` has it by */
  constructor(id, isPacket = false) {
    this.id = id;
    this.isPacket = isPacket;
  }
  /** Closes it, unless a socket was made of it. */
  close() {
    release(this.id);
  }
}
