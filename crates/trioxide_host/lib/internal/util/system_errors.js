// The names of the system's errors, for node:util.

import { DESCRIPTIONS, checkNumber, outOfRange } from 'internal/errors';
import { provide } from 'internal/optional';
import { errors, other_errors } from 'native:os';

/** Those that are libuv's own, and so have the same number everywhere. */
const OWN = {
  EAI_ADDRFAMILY: -3000,
  EAI_AGAIN: -3001,
  EAI_BADFLAGS: -3002,
  EAI_CANCELED: -3003,
  EAI_FAIL: -3004,
  EAI_FAMILY: -3005,
  EAI_MEMORY: -3006,
  EAI_NODATA: -3007,
  EAI_NONAME: -3008,
  EAI_OVERFLOW: -3009,
  EAI_SERVICE: -3010,
  EAI_SOCKTYPE: -3011,
  EAI_BADHINTS: -3013,
  EAI_PROTOCOL: -3014,
  ECHARSET: -4080,
  EFTYPE: -4028,
  EOF: -4095,
  UNKNOWN: -4094,
};

const numbers = {
  ...OWN,
  ...Object.fromEntries([...errors(), ...other_errors()].map(([name, number]) => [name, -number])),
};
const known = new Map();
for (const [name, description] of Object.entries(DESCRIPTIONS)) {
  if (name in numbers) known.set(numbers[name], [name, description]);
}

function check(number) {
  checkNumber(number, 'err');
  if (number >= 0 || !Number.isSafeInteger(number)) throw outOfRange('err', 'a negative integer', number);
}

provide('systemErrors', {
  getSystemErrorMap: () => new Map(known),
  getSystemErrorMessage(number) {
    check(number);
    return known.get(number)?.[1];
  },
  getSystemErrorName(number) {
    check(number);
    return known.get(number)?.[0] ?? `Unknown system error ${number}`;
  },
});
