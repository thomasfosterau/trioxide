// The settings of a session, as programs have them and as pairs of a number and a value.

import { invalidArgumentType } from 'internal/errors';
import { checkOptionalObject, invalidSetting, packedLength, tooManyCustomSettings } from 'internal/http2/errors';
import { pack_settings } from 'native:http2';

const MOST_CUSTOM = 10;
const UINT32 = 2 ** 32 - 1;

/** Each setting by its number: its name, whether it is on or off, and the values it can have. */
const SETTINGS = new Map([
  [1, ['headerTableSize', false, 0, UINT32]],
  [2, ['enablePush', true]],
  [3, ['maxConcurrentStreams', false, 0, UINT32]],
  [4, ['initialWindowSize', false, 0, 2 ** 31 - 1]],
  [5, ['maxFrameSize', false, 16384, 2 ** 24 - 1]],
  [6, ['maxHeaderListSize', false, 0, UINT32]],
  [8, ['enableConnectProtocol', true]],
]);

export const getDefaultSettings = () => ({
  __proto__: null,
  headerTableSize: 4096,
  enablePush: true,
  initialWindowSize: 65535,
  maxFrameSize: 16384,
  maxConcurrentStreams: UINT32,
  maxHeaderSize: 65535,
  maxHeaderListSize: 65535,
  enableConnectProtocol: false,
});

function checkRange(name, value, least, most) {
  if (value !== undefined && (typeof value !== 'number' || value < least || value > most)) {
    throw invalidSetting(name, value, least, most);
  }
}

export function checkSettings(settings) {
  if (settings === undefined) return;
  checkOptionalObject(settings.customSettings, 'customSettings', 'an instance of Number');
  if (settings.customSettings) {
    const entries = Object.entries(settings.customSettings);
    if (entries.length > MOST_CUSTOM) throw tooManyCustomSettings();
    for (const [id, value] of entries) {
      checkRange('customSettings:id', Number(id), 0, 0xffff);
      checkRange('customSettings:value', Number(value), 0, UINT32);
    }
  }
  for (const [name, isSwitch, least, most] of SETTINGS.values()) {
    if (!isSwitch) checkRange(name, settings[name], least, most);
  }
  checkRange('maxHeaderSize', settings.maxHeaderSize, 0, UINT32);
  for (const [name, isSwitch] of SETTINGS.values()) {
    const value = settings[name];
    if (isSwitch && value !== undefined && typeof value !== 'boolean') throw invalidSetting(name, value);
  }
}

/** Checks which of the other side's own settings a program asks for. */
export function checkCustomIds(ids) {
  if (ids.length > MOST_CUSTOM) throw tooManyCustomSettings();
}

/** The pairs of settings in the order in which they are sent. */
export function pairsOf(settings) {
  const values = new Map();
  const others = new Map();
  if (typeof settings.customSettings === 'object') {
    for (const id in settings.customSettings) {
      const value = settings.customSettings[id];
      if (typeof value !== 'number') continue;
      if (!(Number(id) > 0 && Number(id) <= 0xffff)) throw invalidSetting('Range Error', Number(id), 0, 0xffff);
      if (!(value > 0 && value <= UINT32)) throw invalidSetting('Range Error', value, 0, UINT32);
      (SETTINGS.has(Number(id)) ? values : others).set(Number(id), value);
    }
  }
  for (const [id, [name, isSwitch]] of SETTINGS) {
    let value = settings[name];
    if (id === 6 && settings.maxHeaderSize !== undefined && settings.maxHeaderSize !== value) {
      process.emitWarning('settings.maxHeaderSize overwrite settings.maxHeaderListSize');
      value = settings.maxHeaderSize;
    }
    if (typeof value === (isSwitch ? 'boolean' : 'number')) values.set(id, Number(value));
  }
  const sorted = [...values].sort(([a], [b]) => a - b);
  return [...sorted, ...others].flat();
}

function put(settings, id, value) {
  const known = SETTINGS.get(id);
  if (known === undefined) {
    settings.customSettings ??= {};
    settings.customSettings[id] = value;
    return;
  }
  const [name, isSwitch] = known;
  if (id === 6) settings.maxHeaderSize = value;
  settings[name] = isSwitch ? value !== 0 : value;
}

/** The settings of a session. Of those that Node doesn't know it tells the ones in `customIds`. */
export function settingsFrom(pairs, customIds) {
  // Their order is that of Node's.
  const settings = {
    headerTableSize: 0,
    enablePush: false,
    initialWindowSize: 0,
    maxFrameSize: 0,
    maxConcurrentStreams: 0,
    maxHeaderListSize: 0,
    maxHeaderSize: 0,
    enableConnectProtocol: false,
  };
  for (let i = 0; i < pairs.length; i += 2) {
    const isShown = SETTINGS.has(pairs[i]) || customIds === undefined || customIds.includes(pairs[i]);
    if (isShown) put(settings, pairs[i], pairs[i + 1]);
  }
  return settings;
}

export function getPackedSettings(settings) {
  checkOptionalObject(settings, 'settings');
  checkSettings(settings);
  return pack_settings(pairsOf({ ...settings }));
}

export function getUnpackedSettings(packed, options = {}) {
  if (!ArrayBuffer.isView(packed) || packed.length === undefined) {
    throw invalidArgumentType('buf', 'an instance of Buffer or TypedArray', packed);
  }
  if (packed.length % 6 !== 0) throw packedLength();
  const settings = {};
  for (let at = 0; at < packed.length; at += 6) {
    const bytes = Array.from({ length: 6 }, (_, i) => packed[at + i]);
    const id = bytes[0] * 256 + bytes[1];
    put(settings, id, bytes.slice(2).reduce((sum, byte) => sum * 256 + byte, 0));
  }
  if (options?.validate) checkSettings(settings);
  return settings;
}
