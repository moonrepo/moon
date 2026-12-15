import fs from 'fs';

import { parse } from 'semver';
import vscode from 'vscode';

import { findConfigDir, getHostedSchemaUrl, getLocalSchemaPath, getSchemaName } from './schemas';
import type { Workspace } from './workspace';

// https://github.com/redhat-developer/vscode-yaml/blob/main/src/schema-extension-api.ts
interface YamlExtensionApi {
	registerContributor(
		schema: string,
		requestSchema: (resource: string) => string | undefined,
		requestSchemaContent: (uri: string) => Promise<string> | string,
	): boolean;
}

/**
 * Validate moon's YAML configs with the schemas of the moon version that each
 * workspace uses. A schema contributed through the YAML extension's API takes
 * precedence over `yaml.schemas` settings, other extensions' `yamlValidation`,
 * and SchemaStore, while a `$schema` in the file still takes precedence over it.
 */
export function registerYamlSchemas(workspace: Workspace) {
	// Config directory -> moon major version
	const majorVersions = new Map<string, number>();

	// Must be registered before the workspace is found, which happens on activation
	workspace.onDidChangeWorkspace(() => {
		const { binPath, configDir } = workspace;

		if (!binPath || !configDir) {
			return;
		}

		void workspace.getMoonVersion().then((version) => {
			const major = parse(version)?.major;

			if (major) {
				majorVersions.set(configDir, major);
			}
		});

		// Generate the schemas for the workspace's moon version into its cache.
		// This is a no-op if they exist for the current version.
		workspace.execMoon(['sync', 'config-schemas']).catch((error: unknown) => {
			workspace.logger.appendLine(`Failed to generate config schemas: ${String(error)}`);
		});
	});

	const requestSchema = (resource: string): string | undefined => {
		const uri = vscode.Uri.parse(resource);

		if (uri.scheme !== 'file') {
			return undefined;
		}

		const folder = vscode.workspace.getWorkspaceFolder(uri);
		const configDir = folder ? findConfigDir(uri.fsPath, folder.uri.fsPath) : undefined;
		const name = configDir ? getSchemaName(uri.fsPath, configDir) : undefined;

		if (!configDir || !name) {
			return undefined;
		}

		const localPath = getLocalSchemaPath(configDir, name);

		if (fs.existsSync(localPath)) {
			return vscode.Uri.file(localPath).toString();
		}

		// Fallback when they haven't been generated, like when a config is invalid
		const major = majorVersions.get(configDir);

		return major ? getHostedSchemaUrl(major, name) : undefined;
	};

	void (async () => {
		try {
			const yaml = vscode.extensions.getExtension<YamlExtensionApi>('redhat.vscode-yaml');
			const api = await yaml?.activate();

			// Schemas are file or https URIs, which the YAML extension loads itself
			api?.registerContributor('moon', requestSchema, () => '');
		} catch (error: unknown) {
			workspace.logger.appendLine(`Failed to register config schemas: ${String(error)}`);
		}
	})();
}
