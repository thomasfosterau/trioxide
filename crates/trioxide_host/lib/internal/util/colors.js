// Whether to write in colour.

/** How many bits of colour the environment asks for, if it does. */
export function forcedDepth(env = process.env) {
  const { FORCE_COLOR } = env;
  if (FORCE_COLOR === undefined) return undefined;
  if (['', '1', 'true'].includes(FORCE_COLOR)) return 4;
  return { 2: 8, 3: 24 }[FORCE_COLOR] ?? 1;
}

export function hasColors(stream) {
  const forced = forcedDepth();
  if (forced !== undefined) return forced > 2;
  if (!stream?.isTTY) return false;
  return typeof stream.getColorDepth !== 'function' || stream.getColorDepth() > 2;
}

const code = (number) => `\x1b[${number}m`;

/** The codes messages use, which are empty where there is no colour. */
export function palette(isColored) {
  const color = (number) => (isColored ? code(number) : '');
  return { blue: color(34), gray: color(90), green: color(32), red: color(31), white: color(39) };
}
