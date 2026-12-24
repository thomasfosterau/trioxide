// Programs that `trioxide native` can't compile: there is no source for what they import.
import { execSync } from 'node:child_process';
import missing from './missing.js';

console.log(execSync, missing);
