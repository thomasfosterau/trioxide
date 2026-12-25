// `node:inspector`, for programs that ask whether something debugs them. Nothing can debug a compiled
// program: it's machine code without V8's inspector. A session answers each command as one of V8's
// does that it doesn't know.

import { EventEmitter } from 'events';
import { checkFunction, checkObject, checkString, codedError } from 'internal/errors';
import { isMainThread } from 'worker_threads';

function checkUnconnected(isConnected) {
  if (!isConnected) return;
  throw codedError(Error, 'ERR_INSPECTOR_ALREADY_CONNECTED', 'The inspector session is already connected');
}

class Session extends EventEmitter {
  #isConnected = false;

  connect() {
    checkUnconnected(this.#isConnected);
    this.#isConnected = true;
  }

  connectToMainThread() {
    if (isMainThread) throw codedError(Error, 'ERR_INSPECTOR_NOT_WORKER', 'Current thread is not a worker');
    this.connect();
  }

  post(method, params, callback) {
    checkString(method, 'method');
    const [own, answer] = !callback && typeof params === 'function' ? [null, params] : [params, callback];
    if (own) checkObject(own, 'params');
    if (answer) checkFunction(answer, 'callback');
    if (!this.#isConnected) {
      throw codedError(Error, 'ERR_INSPECTOR_NOT_CONNECTED', 'Session is not connected');
    }
    if (!answer) return;
    try {
      answer(codedError(Error, 'ERR_INSPECTOR_COMMAND', `Inspector error -32601: '${method}' wasn't found`));
    } catch (error) {
      process.emitWarning(error);
    }
  }

  disconnect() {
    this.#isConnected = false;
  }
}

function open() {
  throw codedError(Error, 'ERR_INSPECTOR_NOT_AVAILABLE', 'Inspector is not available');
}

function close() {}

/** The address of the debugger's server, of which there is none */
function url() {}

function waitForDebugger() {
  throw codedError(Error, 'ERR_INSPECTOR_NOT_ACTIVE', 'Inspector is not active');
}

/** Methods that would tell a debugger something */
const unheard = (names, check = () => {}) => {
  const methods = {};
  for (const name of names) methods[name] = { [name]: (...args) => check(...args) }[name];
  return methods;
};

// It only writes to the debugger, never to the standard streams.
const console = unheard([
  'debug', 'error', 'info', 'log', 'warn', 'dir', 'dirxml', 'table', 'trace', 'group', 'groupCollapsed',
  'groupEnd', 'clear', 'count', 'countReset', 'assert', 'profile', 'profileEnd', 'time', 'timeLog', 'timeEnd',
  'timeStamp', 'context',
]);
const Network = unheard(
  ['requestWillBeSent', 'responseReceived', 'loadingFinished', 'loadingFailed', 'dataSent', 'dataReceived'],
  (params = {}) => checkObject(params, 'params'),
);
const NetworkResources = unheard(['put'], (address, data) => {
  checkString(address, 'url');
  checkString(data, 'data');
});

export { Network, NetworkResources, Session, close, console, open, url, waitForDebugger };
export default { open, close, url, waitForDebugger, console, Session, Network, NetworkResources };
