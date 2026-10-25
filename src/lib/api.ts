// Typed wrappers over the Rust commands. The frontend never touches the
// filesystem or SQL; everything goes through here.
import { invoke } from "@tauri-apps/api/core";
import { type UnlistenFn, listen } from "@tauri-apps/api/event";

export type ProviderId = "claude" | "codex";
export type Mode =
	| "print"
	| "old_print"
	| "handwriting"
	| "sign"
	| "screenshot";
export const MODES: Mode[] = [
	"print",
	"old_print",
	"handwriting",
	"sign",
	"screenshot",
];

export interface ProjectSummary {
	id: number;
	name: string;
	created_at: string;
	page_count: number;
	transcribed_count: number;
}

export interface Crop {
	x: number;
	y: number;
	w: number;
	h: number;
}

export interface PrepSettings {
	rotate: number;
	crop: Crop | null;
	grayscale: boolean;
	auto_levels: boolean;
	contrast: number;
	upscale: boolean;
	sharpen: boolean;
}

export const PREP_NONE: PrepSettings = {
	rotate: 0,
	crop: null,
	grayscale: false,
	auto_levels: false,
	contrast: 0,
	upscale: false,
	sharpen: false,
};

export const PREP_ENHANCE: PrepSettings = {
	...PREP_NONE,
	grayscale: true,
	auto_levels: true,
	upscale: true,
	sharpen: true,
};

export type ImageKind = "original" | "prepared" | "rotated" | "thumb";

export type PageStatus =
	| "none"
	| "queued"
	| "running"
	| "done"
	| "failed"
	| "needs_review";

export interface Page {
	id: number;
	project_id: number;
	ordinal: number;
	source_name: string;
	image_file: string;
	width: number;
	height: number;
	prep: PrepSettings;
	status: PageStatus;
	edited: boolean;
}

export type RunStatus =
	| "queued"
	| "running"
	| "succeeded"
	| "failed"
	| "cancelled";

export interface Run {
	id: number;
	page_id: number;
	stage: string;
	provider: ProviderId;
	model: string | null;
	effort: string | null;
	mode: Mode;
	prompt_version: string;
	status: RunStatus;
	queued_at: string;
	started_at: string | null;
	finished_at: string | null;
	error: string | null;
}

export interface Uncertain {
	start: number;
	end: number;
	alternatives: string[];
	/** UTF-16 [start, end), computed by Rust. Use this for highlighting. */
	utf16?: [number, number];
}

export type BlockKind =
	| "heading"
	| "paragraph"
	| "list_item"
	| "table_cell"
	| "caption"
	| "other";

export interface Block {
	id: string;
	kind: BlockKind;
	text: string;
	region: Crop | null;
	uncertain: Uncertain[];
	illegible: boolean;
}

export interface Change {
	block_id: string;
	rule: string;
	before: string;
	after: string;
	at: number;
	visible: boolean;
}

export interface Warning {
	block_id: string;
	kind: string;
	text: string;
	start: number;
	end: number;
	utf16: [number, number];
}

export interface VersionMeta {
	page_language: string[];
	script_encoding_seen: string | null;
	notes: string;
	needs_review: boolean;
	raw_text: string | null;
	parse_notes: string[];
	changes: Change[];
	warnings: Warning[];
}

export interface Version {
	id: number;
	page_id: number;
	stage: "transcribe" | "normalize" | "edit" | string;
	run_id: number | null;
	blocks: Block[];
	meta: VersionMeta;
	created_at: string;
	is_current: boolean;
	parent_version_id: number | null;
}

export interface ProviderStatus {
	id: ProviderId;
	found: boolean;
	path: string | null;
	version: string | null;
	warning: string | null;
}

export interface ModelInfo {
	id: string;
	label: string;
	default: boolean;
}

export interface ImportReport {
	added: number[];
	errors: { name: string; error: string }[];
}

export interface AppInfo {
	version: string;
	data_dir: string;
	prompt_version: string;
}

export type AppEvent =
	| { kind: "run_updated"; run: Run }
	| { kind: "page_updated"; page_id: number };

export const api = {
	appInfo: () => invoke<AppInfo>("app_info"),
	listProjects: () => invoke<ProjectSummary[]>("list_projects"),
	createProject: (name: string) => invoke<number>("create_project", { name }),
	renameProject: (id: number, name: string) =>
		invoke<void>("rename_project", { id, name }),
	deleteProject: (id: number) => invoke<void>("delete_project", { id }),
	listPages: (projectId: number) => invoke<Page[]>("list_pages", { projectId }),
	importFiles: (projectId: number, paths: string[]) =>
		invoke<ImportReport>("import_files", { projectId, paths }),
	importImageData: (projectId: number, name: string, dataBase64: string) =>
		invoke<number>("import_image_data", { projectId, name, dataBase64 }),
	deletePage: (pageId: number) => invoke<void>("delete_page", { pageId }),
	pageImage: (pageId: number, kind: ImageKind) =>
		invoke<ArrayBuffer>("page_image", { pageId, kind }),
	setPrep: (pageIds: number[], prep: PrepSettings) =>
		invoke<void>("set_prep", { pageIds, prep }),
	providerStatus: () => invoke<ProviderStatus[]>("provider_status"),
	listModels: (providerId: ProviderId) =>
		invoke<ModelInfo[]>("list_models", { providerId }),
	setProviderPath: (providerId: ProviderId, path: string | null) =>
		invoke<void>("set_provider_path", { providerId, path }),
	transcribe: (
		pageIds: number[],
		providerId: ProviderId,
		model: string | null,
		effort: string | null,
		mode: Mode,
	) =>
		invoke<Run[]>("transcribe", { pageIds, providerId, model, effort, mode }),
	cancelRun: (runId: number) => invoke<void>("cancel_run", { runId }),
	retryRun: (runId: number) => invoke<Run>("retry_run", { runId }),
	recentRuns: () => invoke<Run[]>("recent_runs"),
	currentVersion: (pageId: number) =>
		invoke<Version | null>("current_version", { pageId }),
	listVersions: (pageId: number) =>
		invoke<Version[]>("list_versions", { pageId }),
	setCurrentVersion: (versionId: number) =>
		invoke<void>("set_current_version", { versionId }),
	saveEdit: (
		pageId: number,
		baseVersionId: number,
		edits: { id: string; text: string }[],
	) => invoke<Version>("save_edit", { pageId, baseVersionId, edits }),
	pageText: (pageId: number) => invoke<string>("page_text", { pageId }),
	projectText: (projectId: number, pageBreaks: boolean) =>
		invoke<string>("project_text", { projectId, pageBreaks }),
	exportTxt: (projectId: number, path: string, pageBreaks: boolean) =>
		invoke<void>("export_txt", { projectId, path, pageBreaks }),
	getSettings: () => invoke<Record<string, string>>("get_settings"),
	setSetting: (key: string, value: string) =>
		invoke<void>("set_setting", { key, value }),
};

export function onAppEvent(
	handler: (e: AppEvent) => void,
): Promise<UnlistenFn> {
	return listen<AppEvent>("akkhara:event", (e) => handler(e.payload));
}

export function errorText(e: unknown): string {
	return typeof e === "string"
		? e
		: e instanceof Error
			? e.message
			: JSON.stringify(e);
}
