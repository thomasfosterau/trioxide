import { setImmediate as immediately, setTimeout as later } from 'node:timers';
import { setImmediate as immediate, setInterval as every, setTimeout as sleep } from 'node:timers/promises';

export async function main(): Promise<void> {
  const order: string[] = [];
  later((value: string) => order.push(value), 5, 'timeout 5');
  later(() => order.push('timeout 1'), 1);
  // Set first but due last.
  const cleared = later(() => order.push('never'), 2);
  clearTimeout(cleared);
  process.nextTick(() => order.push('tick'));
  queueMicrotask(() => order.push('microtask'));
  console.log(await sleep(20, 'slept'), await immediate('now'));
  console.log(order);

  await new Promise<void>((resolve) => {
    immediately((name: string) => {
      console.log(name);
      resolve();
    }, 'immediate');
  });

  let count = 0;
  for await (const value of every(1, 'again')) {
    if (++count === 3) {
      console.log(value, count);
      break;
    }
  }
  // Timers of the same delay run in the order they were set, however many there are.
  const many: number[] = [];
  await new Promise<void>((resolve) => {
    for (let i = 0; i < 2000; i++) later(() => many.push(i) === 2000 && resolve(), 3);
  });
  console.log(many.every((value, index) => value === index));
  const refreshed = later(() => order.push('refreshed'), 10);
  await sleep(5);
  refreshed.refresh();
  await sleep(30);
  console.log(order.at(-1), refreshed.hasRef(), refreshed.unref().hasRef());

  // Outside of jobs, ticks come first.
  const within: string[] = [];
  later(() => {
    queueMicrotask(() => {
      within.push('microtask');
      process.nextTick(() => within.push('its tick'));
      queueMicrotask(() => within.push('its microtask'));
    });
    process.nextTick(() => within.push('tick'));
  }, 1);
  await sleep(10);
  console.log(within);
}
