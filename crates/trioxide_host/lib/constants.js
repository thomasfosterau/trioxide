// node:constants: those of node:os and node:fs in one. Node's also has those of node:crypto.

import { constants as files } from 'internal/fs/stats';
import { constants as system } from 'os';

export default Object.freeze({
  ...system.dlopen,
  ...system.errno,
  ...system.priority,
  ...system.signals,
  ...files,
});
