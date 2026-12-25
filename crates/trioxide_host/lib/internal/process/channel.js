// `process.send` and what goes with it, in a program that another one started with a channel.

import { setUpChannel } from 'internal/ipc';
import { provide } from 'internal/optional';

const isMessage = (name) => name === 'message' || name === 'disconnect';

provide('process/channel', () => {
  const { env } = process;
  const descriptor = env.NODE_CHANNEL_FD;
  if (descriptor === undefined) return;
  delete env.NODE_CHANNEL_FD;
  delete env.NODE_CHANNEL_SERIALIZATION_MODE;
  const control = setUpChannel(process, Number(descriptor));
  control.refCounted();
  control.unrefCounted();
  process.on('newListener', (name) => {
    if (isMessage(name)) control.refCounted();
  });
  process.on('removeListener', (name) => {
    if (isMessage(name)) control.unrefCounted();
  });
});
