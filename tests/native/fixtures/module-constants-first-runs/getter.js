// The same with a getter that only a descriptor has.

const target = Object.defineProperty({}, 'it', { get: () => LATER });
export const early = target.it;

var LATER = 24;
export const late = () => target.it;
