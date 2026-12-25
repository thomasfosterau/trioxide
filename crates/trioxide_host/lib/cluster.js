// `node:cluster`: copies of the program that share its servers.
//
// The runtime evaluates this first in a program that has it, as a worker says that it's there
// whatever its own module does.

import { createPrimary } from 'internal/cluster/primary';
import { createChild } from 'internal/cluster/child';
import { provide } from 'internal/optional';

const cluster = 'NODE_UNIQUE_ID' in process.env ? createChild() : createPrimary();
provide('cluster', cluster);
if (cluster.isWorker) {
  cluster._setupWorker();
  delete process.env.NODE_UNIQUE_ID;
}

export default cluster;
export const {
  SCHED_NONE,
  SCHED_RR,
  Worker,
  disconnect,
  fork,
  isMaster,
  isPrimary,
  isWorker,
  schedulingPolicy,
  settings,
  setupMaster,
  setupPrimary,
  worker,
  workers,
} = cluster;
