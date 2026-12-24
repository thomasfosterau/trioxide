// node:process: the object, its events, and signals.
import process, { argv, env, nextTick, versions } from 'node:process';

function shape() {
  console.log(process === globalThis.process, argv === process.argv, env === process.env);
  console.log(typeof process.version, process.version === `v${versions.node}`, typeof versions.node);
  console.log(typeof process.arch, typeof process.execPath, process.release.name);
  console.log(typeof process.on, process.listenerCount('exit'), Object.prototype.toString.call(process));
  const before = process.cwd();
  process.chdir('/');
  console.log(process.cwd());
  process.chdir(before);
  console.log(process.cwd() === before);
}

const next = () => new Promise<void>((resolve) => setImmediate(resolve));

async function errors() {
  process.once('uncaughtException', (error, origin) => console.log('uncaught', error.message, origin));
  setImmediate(() => {
    throw new Error('from a task');
  });
  await next();
  await next();
  process.once('unhandledRejection', (reason, promise) => console.log('unhandled', reason, promise instanceof Promise));
  Promise.reject('no reason');
  await next();
  await next();
  process.stderr.write = () => true;
  process.on('warning', (warning) => console.log(warning.name, warning.message, (warning as { code?: string }).code));
  process.emitWarning('careful', 'OwnWarning', 'OWN001');
  await next();
}

async function signals() {
  const never = () => console.log('never');
  process.on('SIGUSR2', never);
  process.off('SIGUSR2', never);
  const received = new Promise<void>((resolve) => {
    process.once('SIGUSR1', (...args) => {
      console.log('got', ...args);
      resolve();
    });
  });
  process.on('SIGWINCH', never);
  process.off('SIGWINCH', never);
  console.log(process.kill(process.pid, 'SIGUSR1'), process.kill(process.pid, 0));
  // Signals don't keep a program running.
  const timer = setInterval(() => {}, 1000);
  await received;
  clearInterval(timer);
  console.log(process.listenerCount('SIGUSR1'));
  for (const wrong of [() => process.kill(process.pid, 'SIGNONE'), () => process.kill(2 ** 22 + 1, 0), () => process.on('SIGKILL', never)]) {
    try {
      wrong();
    } catch (error) {
      const { name, message, code } = error as Error & { code?: string };
      console.log(name, message, code);
    }
  }
}

export async function main() {
  shape();
  await errors();
  await signals();
  let count = 0;
  process.on('beforeExit', (code) => {
    console.log('before exit', code);
    if (count++ === 0) setTimeout(() => console.log('more work'), 1);
  });
  process.on('exit', (code) => {
    console.log('exit', code, process.exitCode);
    nextTick(() => console.log('never'));
    process.exitCode = 0;
  });
  process.exitCode = 3;
}
