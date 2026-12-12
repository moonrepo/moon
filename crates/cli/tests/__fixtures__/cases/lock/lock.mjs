import fs from 'node:fs';

// Records when the task starts and ends, so that tests can
// determine how many tasks were running at the same time
const log = process.argv[2];

fs.appendFileSync(log, 'start\n');

await new Promise((resolve) => setTimeout(resolve, 1000));

fs.appendFileSync(log, 'end\n');
