import type { GraphContainer, Id } from './common';
import type {
	InheritedTasksConfig,
	Input,
	MergeStrategy,
	Output,
	TaskDependencyConfig,
	TaskDependencyType,
	TaskOperatingSystem,
	TaskOptionAffectedFilesConfig,
	TaskOptionLock,
	TaskOptionOnFailureEntry,
	TaskOutputStyle,
	TaskPreset,
	TaskPriority,
	TaskType,
	TaskUnixShell,
	TaskWindowsShell,
} from './tasks-config';

export interface InheritedTasks {
	configs: Record<string, InheritedTasksConfig>;
	layers: Record<string, string[]>;
}

/** Options are omitted when they're the default value. */
export interface TaskOptions {
	affectedFiles?: TaskOptionAffectedFilesConfig | boolean | 'args' | 'env' | null;
	cache?: boolean | 'local' | 'remote';
	cacheKey?: string | null;
	cacheLifetime?: string | null;
	envFiles?: string[] | null;
	envOverride?: boolean | string[];
	inferInputs?: boolean;
	internal?: boolean;
	interactive?: boolean;
	lock?: TaskOptionLock | null;
	mergeArgs?: MergeStrategy;
	mergeChecks?: MergeStrategy;
	mergeDeps?: MergeStrategy;
	mergeEnv?: MergeStrategy;
	mergeInputs?: MergeStrategy;
	mergeOutputs?: MergeStrategy;
	mergeTags?: MergeStrategy;
	mergeToolchains?: MergeStrategy;
	onFailure?: TaskOptionOnFailureEntry | null;
	os?: TaskOperatingSystem[] | null;
	outputStyle?: TaskOutputStyle | null;
	persistent?: boolean;
	priority?: TaskPriority;
	retryCount?: number;
	runDepsInParallel?: boolean;
	runInCI?: boolean;
	runInSyncPhase?: boolean;
	runFromWorkspaceRoot?: boolean;
	shell?: boolean | null;
	timeout?: number | null;
	unixShell?: TaskUnixShell | null;
	windowsShell?: TaskWindowsShell | null;
}

export interface TaskState {
	defaultInputs?: boolean;
	emptyInputs?: boolean;
	expanded?: boolean;
	rootLevel?: boolean;
}

export interface TaskFileInput {
	affectedOnly?: boolean;
	content?: string | null;
	optional?: boolean | null;
}

export interface TaskGlobInput {
	affectedOnly?: boolean;
	cache?: boolean;
}

export interface TaskFileOutput {
	optional?: boolean;
}

// oxlint-disable-next-line @typescript-eslint/no-empty-interface
export interface TaskGlobOutput {}

export interface Task {
	args?: string[];
	command: string;
	deps?: TaskDependencyConfig[];
	description?: string | null;
	env?: Record<string, string>;
	id: Id;
	inputs?: Input[];
	inputEnv?: string[];
	inputFiles?: Record<string, TaskFileInput>;
	inputGlobs?: Record<string, TaskGlobInput>;
	options: TaskOptions;
	outputs?: Output[];
	outputFiles?: Record<string, TaskFileOutput>;
	outputGlobs?: Record<string, TaskGlobOutput>;
	preset?: TaskPreset | null;
	script?: string | null;
	state: TaskState;
	tags?: Id[];
	target: string;
	toolchains?: Id[];
	type: TaskType;
}

export interface TaskFragment {
	target: string;
	toolchains?: Id[];
}

export type TaskGraph = GraphContainer<Task, TaskDependencyType>;
