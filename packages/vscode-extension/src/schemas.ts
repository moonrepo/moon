import fs from 'fs';
import path from 'path';

// Supports either ".moon" or ".config/moon"
const CONFIG_DIR_NAMES = ['.moon', path.join('.config', 'moon')];

// Files at the root of the config directory, and their schema
const CONFIG_DIR_SCHEMAS = new Map([
	['extensions', 'extensions'],
	['tasks', 'tasks'], // moon v1
	['toolchain', 'toolchain'], // moon v1
	['toolchains', 'toolchains'],
	['workspace', 'workspace'],
]);

function isDir(dir: string): boolean {
	try {
		return fs.statSync(dir).isDirectory();
	} catch {
		return false;
	}
}

function isWithin(child: string, parent: string): boolean {
	const relative = path.relative(parent, child);

	return !relative.startsWith('..') && !path.isAbsolute(relative);
}

/**
 * Find the moon config directory (`.moon` or `.config/moon`) of the workspace
 * that a file belongs to, by walking up from the file, but not above `boundary`
 * (the VS Code workspace folder).
 */
export function findConfigDir(filePath: string, boundary: string): string | undefined {
	let dir = path.dirname(filePath);

	while (isWithin(dir, boundary)) {
		for (const name of CONFIG_DIR_NAMES) {
			const configDir = path.join(dir, name);

			if (isDir(configDir)) {
				return configDir;
			}
		}

		const parent = path.dirname(dir);

		if (parent === dir) {
			break;
		}

		dir = parent;
	}

	return undefined;
}

/**
 * Return the name of the schema (as moon generates it) that a YAML config file
 * is validated against, or undefined if it's not a moon config.
 */
export function getSchemaName(filePath: string, configDir: string): string | undefined {
	const ext = path.extname(filePath);

	if (ext !== '.yml' && ext !== '.yaml') {
		return undefined;
	}

	const name = path.basename(filePath, ext);

	if (isWithin(filePath, configDir)) {
		const [first, ...rest] = path.relative(configDir, filePath).split(path.sep);

		if (rest.length === 0 && CONFIG_DIR_SCHEMAS.has(name)) {
			return CONFIG_DIR_SCHEMAS.get(name);
		}

		if (first === 'tasks') {
			return 'tasks';
		}
	}

	if (name === 'moon') {
		return 'project';
	}

	if (name === 'template') {
		return 'template';
	}

	return undefined;
}

/** Path to a schema that moon generated in the workspace's cache. */
export function getLocalSchemaPath(configDir: string, name: string): string {
	return path.join(configDir, 'cache', 'schemas', `${name}.json`);
}

/** URL of a schema for a moon major version, hosted on moonrepo.dev. */
export function getHostedSchemaUrl(majorVersion: number, name: string): string {
	return `https://moonrepo.dev/schemas/v${majorVersion}/${name}.json`;
}
