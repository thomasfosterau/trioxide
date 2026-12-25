// Programs that `trioxide native` can't compile: there is no source for what they import.
import repl from 'node:repl';
import missing from './missing.js';

console.log(repl, missing);
