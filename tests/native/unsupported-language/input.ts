// Programs that `trioxide native` can't compile: there is no source for what they import.
import cluster from 'node:inspector';
import missing from './missing.js';

console.log(cluster, missing);
