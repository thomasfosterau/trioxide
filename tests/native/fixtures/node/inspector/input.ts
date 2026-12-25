import inspector, { Session, url } from 'node:inspector';
import { Session as PromiseSession } from 'node:inspector/promises';

function tryIt(label: string, run: () => unknown): void {
  try {
    console.log(label, run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

export async function main(): Promise<void> {
  // What programs ask to find out whether something debugs them.
  console.log(url(), inspector.url() !== undefined);
  tryIt('wait', () => inspector.waitForDebugger());
  console.log(Object.keys(inspector), Object.keys(inspector.console), Object.keys(inspector.Network));
  inspector.console.log('not shown');

  const session = new Session();
  tryIt('early', () => session.post('Some.command'));
  session.disconnect();
  session.connect();
  tryIt('again', () => session.connect());
  tryIt('main', () => session.connectToMainThread());
  session.post('Some.command', (error, result) => console.log(String(error), (error as NodeJS.ErrnoException).code, result));
  session.post('Some.command', { a: 1 }, (error) => console.log(String(error)));
  session.post('Some.command');
  tryIt('method', () => session.post(5 as unknown as string));
  tryIt('params', () => session.post('Some.command', 5 as unknown as object));
  tryIt('callback', () => session.post('Some.command', {}, 5 as unknown as () => void));
  session.disconnect();
  tryIt('late', () => session.post('Some.command'));

  const other = new PromiseSession();
  other.connect();
  await other.post('Some.command').catch((error: unknown) => console.log(String(error)));
  other.disconnect();
  await other.post('Some.command').catch((error: unknown) => console.log(String(error)));
}
