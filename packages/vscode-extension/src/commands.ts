import fs from 'fs';
import path from 'path';

import { satisfies } from 'semver';
import vscode, { ShellExecution, Task, TaskScope } from 'vscode';

import { GraphVisualizerView } from './graphVisualizerView';
import type { Workspace } from './workspace';

const LEGACY_SCHEMAS_DIR = './.moon/cache/schemas/';

function toPosixPath(value: string): string {
	return value.split(path.sep).join('/');
}

function yamlFiles(pathWithoutExt: string): string[] {
	return [`${pathWithoutExt}.yml`, `${pathWithoutExt}.yaml`];
}

export async function checkProject(
	project: string,
	workspace: Workspace,
	modifier?: (task: Task) => void,
) {
	if (!workspace.root || !workspace.binPath) {
		return;
	}

	const task = new Task(
		{ project, type: 'moon' },
		TaskScope.Workspace,
		`moon check ${project}`,
		'moon',
		new ShellExecution(
			workspace.binPath,
			[
				'check',
				project,
				'--log',
				vscode.workspace.getConfiguration('moon').get('logLevel', 'info'),
			],
			{
				cwd: workspace.root,
			},
		),
	);

	modifier?.(task);

	await vscode.tasks.executeTask(task);
}

export async function runTask(
	target: string,
	workspace: Workspace,
	modifier?: (task: Task) => void,
) {
	if (!workspace.root || !workspace.binPath || !target) {
		return;
	}

	const task = new Task(
		{ target, type: 'moon' },
		TaskScope.Workspace,
		`moon run ${target}`,
		'moon',
		new ShellExecution(
			workspace.binPath,
			[
				'run',
				...target.split(' '),
				'--log',
				vscode.workspace.getConfiguration('moon').get('logLevel', 'info'),
			],
			{
				cwd: workspace.root,
			},
		),
	);

	modifier?.(task);

	await vscode.tasks.executeTask(task);
}

export async function runTaskByInput(workspace: Workspace) {
	if (!workspace.root || !workspace.binPath) {
		return;
	}

	const target = await vscode.window.showInputBox({
		prompt: 'In the format of "project`:task" or ":task".',
		title: 'Target(s)',
	});

	if (target) {
		await runTask(target, workspace);
	}
}

export async function viewActionGraph(context: vscode.ExtensionContext, workspace: Workspace) {
	await new GraphVisualizerView(context, workspace, 'action-graph').renderPanel();
}

export async function viewProjectGraph(context: vscode.ExtensionContext, workspace: Workspace) {
	await new GraphVisualizerView(context, workspace, 'project-graph').renderPanel();
}

export async function viewTaskGraph(context: vscode.ExtensionContext, workspace: Workspace) {
	const version = await workspace.getMoonVersion();

	if (satisfies(version, '<1.30.0')) {
		await vscode.window.showErrorMessage(`Task graph requires moon >= 1.30.0, found ${version}`);

		return;
	}

	await new GraphVisualizerView(context, workspace, 'task-graph').renderPanel();
}

export async function appendSchemasConfig(context: vscode.ExtensionContext, workspace: Workspace) {
	const version = await workspace.getMoonVersion();

	if (satisfies(version, '<1.27.0')) {
		await vscode.window.showErrorMessage(`YAML schemas require moon >= 1.27.0, found ${version}`);

		return;
	}

	const vscodeDir = path.join(workspace.folder!.uri.fsPath, '.vscode');
	const settingsPath = path.join(vscodeDir, 'settings.json');

	const settings = (
		fs.existsSync(settingsPath) ? JSON.parse(fs.readFileSync(settingsPath, 'utf8')) : {}
	) as Record<string, unknown>;

	const existingSchemas = (
		typeof settings['yaml.schemas'] === 'object' && settings['yaml.schemas'] !== null
			? settings['yaml.schemas']
			: {}
	) as Record<string, unknown>;

	// Paths in `yaml.schemas` are relative to the VS Code workspace folder,
	// and use forward slashes on every platform
	const configDir = path.posix.join(
		toPosixPath(workspace.rootPrefix),
		toPosixPath(workspace.configDirName),
	);
	const schemasDir = `./${configDir}/cache/schemas/`;

	// Remove the schemas we previously added, as some no longer exist (like
	// `toolchain.json`), and older versions always used the `.moon` directory
	const schemas = Object.fromEntries(
		Object.entries(existingSchemas).filter(
			([schemaPath]) =>
				!schemaPath.startsWith(schemasDir) && !schemaPath.startsWith(LEGACY_SCHEMAS_DIR),
		),
	);

	settings['yaml.schemas'] = {
		...schemas,
		[`${schemasDir}extensions.json`]: yamlFiles(`${configDir}/extensions`),
		[`${schemasDir}project.json`]: yamlFiles('**/moon'),
		[`${schemasDir}tasks.json`]: yamlFiles(`${configDir}/tasks/**/*`),
		[`${schemasDir}template.json`]: yamlFiles('**/template'),
		[`${schemasDir}toolchains.json`]: yamlFiles(`${configDir}/toolchains`),
		[`${schemasDir}workspace.json`]: yamlFiles(`${configDir}/workspace`),
	};

	if (!fs.existsSync(vscodeDir)) {
		fs.mkdirSync(vscodeDir);
	}

	fs.writeFileSync(settingsPath, JSON.stringify(settings, null, 2));

	await vscode.window.showInformationMessage('Added `yaml.schemas` to `.vscode/settings.json`');
}
