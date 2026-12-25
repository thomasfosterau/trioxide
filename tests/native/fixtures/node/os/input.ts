import os, { EOL, constants, devNull, userInfo } from 'node:os';

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    const { name, code, message, errno, syscall } = error as NodeJS.ErrnoException;
    console.log(name, code, message, errno, syscall);
  }
}

export function main(): void {
  console.log(JSON.stringify(EOL), devNull, constants);
  console.log(os.arch(), os.platform(), os.type(), os.release(), os.version(), os.machine(), os.endianness());
  console.log(os.hostname(), os.homedir(), os.tmpdir(), os.totalmem(), os.availableParallelism());
  console.log(os.networkInterfaces());
  console.log(userInfo(), userInfo({ encoding: 'buffer' }).username);
  const cpus = os.cpus();
  console.log(cpus.length, cpus[0].model, Object.keys(cpus[0]), Object.keys(cpus[0].times), cpus[0].times.idle > 0);
  console.log(os.freemem() > 0, os.freemem() < os.totalmem(), os.uptime() > 1, os.loadavg().length);
  console.log(os.getPriority(), os.getPriority(process.pid));
  os.setPriority(5);
  console.log(os.getPriority());
  attempt(() => os.getPriority(2 ** 30));
  attempt(() => os.getPriority('1' as never));
  attempt(() => os.setPriority(1.5));
  attempt(() => os.setPriority(0, 20));
  attempt(() => os.setPriority(2 ** 30, 1));
  console.log(`${os.arch}`, Object.keys(os));
}
