// Timers that are cleared, refreshed and unreferenced, some while others run.
import { setTimeout as sleep } from 'node:timers/promises';

const log = (...it: unknown[]) => console.log(...it);

async function immediates() {
  const first = setImmediate(() => {
    log('first');
    clearImmediate(second);
  });
  const second = setImmediate(() => log('never'));
  setImmediate((a: number, b: string) => log('third', a, b), 1, 'x');
  log(first.hasRef(), first.constructor.name, second.unref().hasRef());
  await sleep(5);
}

async function cleared() {
  const timer = setTimeout(() => log('never'), 2);
  log(timer.hasRef(), timer.constructor.name, typeof +timer, +timer > 0);
  clearTimeout(+timer);
  log(timer.hasRef());
  const other = setTimeout(() => log('never'), 2);
  clearTimeout(String(+other));
  const disposed = setTimeout(() => log('never'), 2);
  disposed[Symbol.dispose]();
  disposed.refresh();
  disposed.close();
  for (const it of [undefined, null, {}, 99_999, 'text']) clearTimeout(it as never);
  // One that another of the same time clears.
  const late = { timer: undefined as NodeJS.Timeout | undefined };
  setTimeout(() => clearTimeout(late.timer), 1);
  late.timer = setTimeout(() => log('never'), 1);
  await sleep(10);
}

async function repeated() {
  let count = 0;
  const interval = setInterval(function (this: unknown, text: string) {
    log('interval', text, this === interval);
    if (++count === 3) clearInterval(interval);
  }, 1, 'argument');
  await sleep(20);
  let runs = 0;
  const refreshed = setTimeout(() => {
    log('refreshed', runs);
    if (runs++ < 2) refreshed.refresh();
  }, 1);
  await sleep(20);
}

function delays() {
  for (const delay of [1, 0, -5, Number.NaN, undefined, 2 ** 40]) {
    const timer = setTimeout(() => {}, delay);
    clearTimeout(timer);
  }
  try {
    (setTimeout as (it: unknown) => void)(5);
  } catch (error) {
    log((error as NodeJS.ErrnoException).code);
  }
  const timer = setTimeout(() => {}, 1e6);
  timer.unref().ref().unref().unref();
  log(timer.hasRef(), Object.prototype.toString.call(timer));
  Object.assign(timer, { own: 5 });
  log((timer as unknown as { own: number }).own, 'own' in timer);
}

export async function main() {
  await immediates();
  await cleared();
  await repeated();
  delays();
}
