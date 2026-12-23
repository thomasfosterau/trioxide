// Programs that `trioxide native` can't compile: there is no source for what they import.
import { readFileSync } from 'node:fs';
import missing from './missing.js';

console.log(readFileSync, missing);
