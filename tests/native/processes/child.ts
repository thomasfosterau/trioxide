// What `main.ts` runs as another process of the same program.
import { basename } from 'node:path';

const [, script, task, ...rest] = process.argv;
console.log('child', basename(script), task, rest, typeof process.send, process.connected);

const tasks: Record<string, () => void> = {
  // Answers until it hears the last one.
  echo() {
    process.on('message', (message: any) => {
      process.send!({ got: message });
      if (message === 'last') process.disconnect();
    });
    process.on('disconnect', () => console.log('child disconnected'));
  },
  // Nothing listens, so it ends.
  end() {
    process.send!(['sent', { nested: [1, null, 'two'] }]);
  },
  fail() {
    process.exitCode = 3;
    throw new Error('child failed');
  },
  // Lots of data, and all of it arrives.
  many() {
    for (let index = 0; index < 2000; index++) process.send!({ index, text: 'é'.repeat(100) });
    process.send!('done', () => process.disconnect());
  },
  // Waits to be told.
  wait() {
    process.once('message', () => console.log('told'));
  },
  plain() {
    console.log(process.env.NODE_CHANNEL_FD, process.env.TRIOXIDE_MODULE, process.channel);
  },
};
tasks[task]();
