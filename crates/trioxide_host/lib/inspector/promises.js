// `node:inspector/promises`

import inspector from 'inspector';

class Session extends inspector.Session {
  post(method, params) {
    return new Promise((resolve, reject) => {
      super.post(method, params, (error, result) => (error ? reject(error) : resolve(result)));
    });
  }
}

export const { Network, NetworkResources, close, console, open, url, waitForDebugger } = inspector;
export { Session };
export default { ...inspector, Session };
