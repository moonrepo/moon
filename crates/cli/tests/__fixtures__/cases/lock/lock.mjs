import fs from 'node:fs';
import path from 'node:path';

// Records when the task starts and ends, so that tests can
// determine how many tasks were running at the same time
// Tasks that run in multiple worktrees log to the same directory
const dir = process.env.LOCK_LOG_DIR ?? '';
const log = path.join(dir, process.argv[2]);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

fs.appendFileSync(log, 'start\n');

if (process.argv[3]) {
	// Runs until the test creates this file (or removes the sandbox)
	while (!fs.existsSync(path.join(dir, process.argv[3])) && fs.existsSync(log)) {
		await sleep(50);
	}
} else {
	await sleep(1000);
}

fs.appendFileSync(log, 'end\n');
