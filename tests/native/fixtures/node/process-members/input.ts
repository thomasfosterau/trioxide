import { mkdtempSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import process, { cpuUsage, getuid } from 'node:process';

type Attempt = () => unknown;

function attempt(run: Attempt): void {
  try {
    console.log(run());
  } catch (error) {
    const { name, code, message } = error as Error & { code?: string };
    console.log(name, code, message);
  }
}

const isCount = (value: unknown) => typeof value === 'number' && Number.isFinite(value) && value >= 0;

function shape(object: object): Record<string, boolean> {
  return Object.fromEntries(Object.entries(object).map(([name, value]) => [name, isCount(value)]));
}

function usage(): void {
  const before = cpuUsage();
  console.log(shape(before), shape(process.threadCpuUsage()));
  let total = 0;
  for (let index = 0; index < 3_000_000; index++) total += Math.sqrt(index);
  const spent = process.cpuUsage(before);
  console.log(total > 0, spent.user + spent.system > 0);
  console.log(shape(process.memoryUsage()), process.memoryUsage.rss() > 100_000);
  console.log(shape(process.resourceUsage()), process.resourceUsage().maxRSS > 100);
  console.log(process.availableMemory() > 0, process.constrainedMemory() >= 0);

  const { heapUsed } = process.memoryUsage();
  const kept = Array.from({ length: 50_000 }, (_, index) => ({ index, text: `${index}` }));
  console.log(process.memoryUsage().heapUsed - heapUsed > 1_000_000, kept.length);

  attempt(() => process.cpuUsage(5 as never));
  attempt(() => process.cpuUsage({ user: -1, system: 0 }));
  attempt(() => process.cpuUsage({ user: 1, system: 'a' } as never));
}

function credentials(): void {
  console.log(getuid!() === process.getuid!(), isCount(process.getuid!()), isCount(process.geteuid!()));
  console.log(isCount(process.getgid!()), isCount(process.getegid!()), process.getgroups!().every(isCount));
  console.log(process.setuid!(process.getuid!()), process.setegid!(process.getegid!()));
  attempt(() => process.setuid!({} as never));
  attempt(() => process.setuid!('nobody-has-this-name'));
  attempt(() => process.setgid!('nobody-has-this-name'));
  attempt(() => process.setuid!(-1));
  attempt(() => process.setgroups!(['nobody-has-this-name']));
  attempt(() => process.setgroups!(1 as never));
  attempt(() => process.initgroups!('nobody-has-this-name', 0));

  const old = process.umask(0o27);
  const directory = mkdtempSync(join(tmpdir(), 'process-'));
  writeFileSync(join(directory, 'file'), '');
  console.log((statSync(join(directory, 'file')).mode & 0o777).toString(8));
  console.log(process.umask().toString(8), process.umask('022').toString(8), process.umask(old) === 0o22);
  attempt(() => process.umask('9'));
  attempt(() => process.umask({} as never));

  writeFileSync(join(directory, '.env'), 'TRIOXIDE_ONE=1\nTRIOXIDE_TWO="two words" # and more\nHOME=/nowhere\n');
  const home = process.env.HOME;
  process.loadEnvFile(join(directory, '.env'));
  console.log(process.env.TRIOXIDE_ONE, process.env.TRIOXIDE_TWO, process.env.HOME === home);
  attempt(() => process.loadEnvFile('/nowhere/.env'));
  rmSync(directory, { recursive: true });
}

function others(): void {
  console.log(isCount(process.ppid), process.ppid !== process.pid, process.debugPort, process.exitCode);
  attempt(() => {
    process.exitCode = 'x' as never;
  });
  attempt(() => {
    process.exitCode = 1.5;
  });
  process.exitCode = '3';
  console.log(process.exitCode);
  process.exitCode = undefined;

  const path = process.getBuiltinModule('node:path') as typeof import('node:path');
  console.log(path.join('a', '..', 'b'), process.getBuiltinModule('path') === path);
  console.log(process.getBuiltinModule('nothing-of-this-name' as never));
  attempt(() => process.getBuiltinModule(1 as never));

  const calls: string[] = [];
  const it = { ref: () => calls.push('ref'), unref: () => calls.push('unref') };
  process.ref(it as never);
  process.unref(it as never);
  process.ref({ [Symbol.for('nodejs.ref')]: () => calls.push('symbol') } as never);
  process.unref({} as never);
  console.log(calls);

  attempt(() => process.kill('a' as never));
  attempt(() => process.kill(process.pid, 'SIGNOTHING'));
  console.log(process.kill(process.pid, 0));
  attempt(() => process.emitWarning(5 as never));
  attempt(() => process.emitWarning('a', 5 as never));

  console.log(process.hasUncaughtExceptionCaptureCallback());
  attempt(() => process.setUncaughtExceptionCaptureCallback(1 as never));
  process.setUncaughtExceptionCaptureCallback((error) => {
    console.log('caught', error.message);
    process.setUncaughtExceptionCaptureCallback(null);
  });
  attempt(() => process.setUncaughtExceptionCaptureCallback(() => {}));
  console.log(process.hasUncaughtExceptionCaptureCallback());
}

const kept = { name: 'kept' };
const forgotten = { name: 'forgotten' };

export async function main(): Promise<void> {
  usage();
  credentials();
  others();
  process.finalization.register(kept, (own, event) => console.log('finalized', own.name, event));
  process.finalization.registerBeforeExit(kept, (own, event) => console.log('finalized', own.name, event));
  process.finalization.register(forgotten, () => console.log('never'));
  process.finalization.unregister(forgotten);
  attempt(() => process.finalization.register(3 as never, () => {}));
  setTimeout(() => {
    throw new Error('late');
  });
  await new Promise((resolve) => setTimeout(resolve, 20));
}
