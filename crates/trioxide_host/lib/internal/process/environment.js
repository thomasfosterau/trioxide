// `process.loadEnvFile`

import { readFileSync } from 'fs';
import { provide } from 'internal/optional';
import { parseEnv } from 'internal/util/parse_env';

function loadEnvFile(path = undefined) {
  const variables = parseEnv(readFileSync(path ?? '.env', 'utf8'));
  for (const [name, value] of Object.entries(variables)) {
    // The environment wins over the file.
    if (process.env[name] === undefined) process.env[name] = value;
  }
}

provide('process/environment', (process) => {
  process.loadEnvFile = loadEnvFile;
});
