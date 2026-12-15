import fs from 'fs';
import os from 'os';
import path from 'path';

import { afterAll, beforeAll, describe, expect, it } from 'vite-plus/test';

import {
	findConfigDir,
	getHostedSchemaUrl,
	getLocalSchemaPath,
	getSchemaName,
} from '../src/schemas';

describe('findConfigDir()', () => {
	let root: string;

	beforeAll(() => {
		root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'moon-vscode-')));

		fs.mkdirSync(path.join(root, 'dotmoon/.moon'), { recursive: true });
		fs.mkdirSync(path.join(root, 'dotmoon/apps/web'), { recursive: true });
		fs.mkdirSync(path.join(root, 'dotconfig/.config/moon/tasks'), { recursive: true });
		fs.mkdirSync(path.join(root, 'none/apps'), { recursive: true });
	});

	afterAll(() => {
		fs.rmSync(root, { force: true, recursive: true });
	});

	it('finds a `.moon` directory in a parent', () => {
		expect(
			findConfigDir(path.join(root, 'dotmoon/apps/web/moon.yml'), path.join(root, 'dotmoon')),
		).toBe(path.join(root, 'dotmoon/.moon'));
	});

	it('finds the `.moon` directory for files within it', () => {
		expect(
			findConfigDir(path.join(root, 'dotmoon/.moon/workspace.yml'), path.join(root, 'dotmoon')),
		).toBe(path.join(root, 'dotmoon/.moon'));
	});

	it('finds a `.config/moon` directory', () => {
		const boundary = path.join(root, 'dotconfig');
		const configDir = path.join(boundary, '.config/moon');

		expect(findConfigDir(path.join(boundary, 'moon.yml'), boundary)).toBe(configDir);
		expect(findConfigDir(path.join(configDir, 'tasks/node.yml'), boundary)).toBe(configDir);
	});

	it('finds a workspace in a sub-folder of the boundary', () => {
		expect(findConfigDir(path.join(root, 'dotmoon/apps/web/moon.yml'), root)).toBe(
			path.join(root, 'dotmoon/.moon'),
		);
	});

	it('doesnt walk above the boundary', () => {
		fs.mkdirSync(path.join(root, '.moon'), { recursive: true });

		expect(
			findConfigDir(path.join(root, 'none/apps/moon.yml'), path.join(root, 'none')),
		).toBeUndefined();

		fs.rmSync(path.join(root, '.moon'), { recursive: true });
	});

	it('returns undefined when there is no workspace', () => {
		expect(findConfigDir(path.join(root, 'none/apps/moon.yml'), root)).toBeUndefined();
	});
});

describe('getSchemaName()', () => {
	const configDir = path.join(os.tmpdir(), 'repo/.moon');

	it('maps configs in the config directory', () => {
		expect(getSchemaName(path.join(configDir, 'workspace.yml'), configDir)).toBe('workspace');
		expect(getSchemaName(path.join(configDir, 'workspace.yaml'), configDir)).toBe('workspace');
		expect(getSchemaName(path.join(configDir, 'toolchains.yml'), configDir)).toBe('toolchains');
		expect(getSchemaName(path.join(configDir, 'extensions.yml'), configDir)).toBe('extensions');
	});

	it('maps moon v1 configs in the config directory', () => {
		expect(getSchemaName(path.join(configDir, 'toolchain.yml'), configDir)).toBe('toolchain');
		expect(getSchemaName(path.join(configDir, 'tasks.yml'), configDir)).toBe('tasks');
	});

	it('maps any file in the tasks directory', () => {
		expect(getSchemaName(path.join(configDir, 'tasks/node.yml'), configDir)).toBe('tasks');
		expect(getSchemaName(path.join(configDir, 'tasks/deep/rust.yaml'), configDir)).toBe('tasks');
	});

	it('maps project and template configs anywhere', () => {
		expect(getSchemaName(path.join(configDir, '../moon.yml'), configDir)).toBe('project');
		expect(getSchemaName(path.join(configDir, '../apps/web/moon.yaml'), configDir)).toBe('project');
		expect(getSchemaName(path.join(configDir, '../templates/a/template.yml'), configDir)).toBe(
			'template',
		);
		expect(getSchemaName(path.join(configDir, 'templates/a/template.yml'), configDir)).toBe(
			'template',
		);
	});

	it('ignores other files', () => {
		expect(getSchemaName(path.join(configDir, 'workspace.json'), configDir)).toBeUndefined();
		expect(getSchemaName(path.join(configDir, 'cache/states/foo.yml'), configDir)).toBeUndefined();
		expect(getSchemaName(path.join(configDir, 'constructor.yml'), configDir)).toBeUndefined();
		expect(getSchemaName(path.join(configDir, '../workspace.yml'), configDir)).toBeUndefined();
		expect(getSchemaName(path.join(configDir, '../.github/ci.yml'), configDir)).toBeUndefined();
	});
});

describe('getLocalSchemaPath()', () => {
	it('points to the cache', () => {
		expect(getLocalSchemaPath(path.join('repo', '.moon'), 'project')).toBe(
			path.join('repo', '.moon', 'cache', 'schemas', 'project.json'),
		);
	});
});

describe('getHostedSchemaUrl()', () => {
	it('includes the major version', () => {
		expect(getHostedSchemaUrl(3, 'workspace')).toBe(
			'https://moonrepo.dev/schemas/v3/workspace.json',
		);
	});
});
