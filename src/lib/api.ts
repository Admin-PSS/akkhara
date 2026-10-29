// Typed wrappers over the Rust commands. The frontend never touches the
// filesystem or SQL; everything goes through here.
import { invoke } from "@tauri-apps/api/core";
import { type UnlistenFn, listen } from "@tauri-apps/api/event";

export type ProviderId =
	| "claude"
	| "codex"
	| "copilot"
	| "anthropic"
	| "openai"
	| "gemini";
/** CLI providers use the user's subscription; API providers read a key from the environment. */
export const PROVIDER_NAMES: Record<ProviderId, string> = {
	claude: "Claude Code",
	codex: "Codex",
	copilot: "GitHub Copilot",
	anthropic: "Anthropic API",
	openai: "OpenAI API",
	gemini: "Gemini API",
};
export const API_KEY_VARS: Partial<Record<ProviderId, string>> = {
	anthropic: "ANTHROPIC_API_KEY",
	openai: "OPENAI_API_KEY",
	gemini: "GEMINI_API_KEY",
};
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
	/** Clockwise turn in degrees that straightens a tilted scan (0 or absent = none). */
	deskew?: number;
	crop: Crop | null;
	grayscale: boolean;
	auto_levels: boolean;
	contrast: number;
	upscale: boolean;
	sharpen: boolean;
	/** 0 = off, 1 = auto (tall pages), 2..6 strips. */
	tiles: number;
}

export const PREP_NONE: PrepSettings = {
	rotate: 0,
	crop: null,
	grayscale: false,
	auto_levels: false,
	contrast: 0,
	upscale: false,
	sharpen: false,
	tiles: 0,
};

export const PREP_ENHANCE: PrepSettings = {
	...PREP_NONE,
	grayscale: true,
	auto_levels: true,
	upscale: true,
	sharpen: true,
};

/** "clean": the page as an export with cleaned pages uses it. */
export type ImageKind = "original" | "prepared" | "rotated" | "clean" | "thumb";

export interface StraightenReport {
	checked: number;
	turned: number;
	kept: number;
	no_lines: number;
	largest: number;
	errors: string[];
}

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
	/** Cut from a two-page scan. */
	origin_part: SplitPart | null;
}

export type SplitPart = "left" | "right" | "front";
export type SplitAction = "split" | "front_cover";

export type Rotation = 0 | 90 | 180 | 270;

/** The AI layout check's proposal for one page. */
export interface AiLayout {
	kind: "spread" | "single" | "wrap_cover" | "blank" | "other";
	rotate: Rotation;
	confident: boolean;
	note: string;
	provider: ProviderId;
	model: string | null;
	prompts: string;
}

/** One row of the page layout review grid. */
export interface LayoutRow {
	page_id: number;
	/** Rotation set in Prepare now. */
	rotate: Rotation;
	/** The AI's rotation if it has checked, else the current one. */
	proposed_rotate: Rotation;
	/** Wide enough to be a spread, after `proposed_rotate`. */
	kind: "spread" | "single";
	/** Proposed cut after `proposed_rotate`, fraction of the width. */
	cut: number;
	ai: AiLayout | null;
	/** Transcribed or queued: never turned or cut here. */
	has_work: boolean;
	origin_part: SplitPart | null;
}

export interface LayoutItem {
	page_id: number;
	rotate: Rotation;
	/** null: only turn it. */
	action: SplitAction | null;
	cut: number;
}

export interface LayoutReport {
	split: number;
	added: number;
	rotated: number;
	errors: string[];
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
	options: Record<string, unknown>;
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
	crosscheck?: {
		provider_b: ProviderId;
		model_b: string | null;
		prep_b: string;
		agreement: number;
		disagreements: number;
		other_text: string;
	} | null;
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
	| { kind: "page_updated"; page_id: number }
	| {
			kind: "import_progress";
			project_id: number;
			done: number;
			total: number;
	  }
	| { kind: "export_progress"; project_id: number; done: number; total: number }
	| { kind: "layout_progress"; project_id: number; done: number; total: number }
	| {
			kind: "straighten_progress";
			project_id: number;
			done: number;
			total: number;
	  }
	| {
			kind: "layout_ai_progress";
			project_id: number;
			done: number;
			total: number;
	  }
	| {
			kind: "layout_ai_done";
			project_id: number;
			checked: number;
			errors: string[];
			cancelled: boolean;
	  }
	| { kind: "eval_progress"; done: number; total: number; page: PageScore }
	| { kind: "eval_done"; report: EvalReport; path: string };

export interface PageScore {
	id: string;
	category: string;
	mode: string;
	graphemes: number;
	cer_raw: number | null;
	cer: number | null;
	seconds: number;
	error: string | null;
	/** Normalized transcription (reports from 2026-10-26 on). */
	text?: string | null;
}

export interface EvalReport {
	config: { provider: ProviderId; model: string | null; prep: string };
	prompt_version: string;
	app_version: string;
	started_at: string;
	folder: string;
	pages: PageScore[];
	overall: number;
	overall_raw: number;
	by_category: Record<string, number>;
	cancelled: boolean;
}

export type Standard = "mlc" | "keep_original";
export const DPIS = [150, 200, 300] as const;
export const DOCX_FONTS = [
	"Myanmar Text",
	"Noto Sans Myanmar",
	"Padauk",
	"Pyidaungsu",
] as const;

export interface Proposal {
	id: number;
	version_id: number;
	run_id: number;
	block_id: string;
	start: number;
	end: number;
	before: string;
	after: string;
	reason: string;
	kind: string;
	accepted: boolean | null;
	context_before: string;
	context_after: string;
	/** The current text no longer contains this span. */
	stale: boolean;
}

export interface Corrections {
	run: Run;
	proposals: Proposal[];
	base_version_id: number;
	current_version_id: number | null;
	dropped: string[];
}

export type Content = "transcript" | "translation" | "both";
export type Direction = "my-en" | "en-my";
export type Register = "formal" | "literary" | "plain";
export type PaliHandling = "keep_with_gloss" | "translate";
export type Task = "summarize" | "explain" | "ask" | "glossary" | "pali";

export interface TBlock {
	id: string;
	text: string;
}

export interface Translation {
	id: number;
	page_id: number;
	run_id: number | null;
	direction: Direction;
	register: Register;
	source_version_id: number | null;
	blocks: TBlock[];
	/** Blocks still untranslated (a failed chunk); translate again to fill. */
	missing: string[];
	edited: boolean;
	notes: string;
	created_at: string;
}

export interface TranslationView {
	translation: Translation;
	/** The page text changed since this translation was made. */
	stale: boolean;
}

export interface GlossaryEntry {
	id: number;
	project_id: number;
	term: string;
	translation: string;
	note: string;
}

export interface Citation {
	ref: string;
	page_id: number;
	block_id: string;
}

export interface Term {
	term: string;
	translation: string;
	note: string;
	refs: string[];
}

export interface ChatMessage {
	id: number;
	chat_id: number;
	role: "user" | "assistant" | "error";
	content: string;
	data: {
		task?: Task;
		focus?: string[];
		citations?: Citation[];
		terms?: Term[];
	};
	run_id: number | null;
	created_at: string;
}

export interface Chat {
	chat_id: number;
	messages: ChatMessage[];
}

export interface ApplyReport {
	version: Version | null;
	applied: number;
	skipped: number;
}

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
	importPdf: (projectId: number, path: string, dpi: number) =>
		invoke<ImportReport>("import_pdf", { projectId, path, dpi }),
	importImageData: (projectId: number, name: string, dataBase64: string) =>
		invoke<number>("import_image_data", { projectId, name, dataBase64 }),
	deletePage: (pageId: number) => invoke<void>("delete_page", { pageId }),
	layoutRows: (projectId: number) =>
		invoke<LayoutRow[]>("layout_rows", { projectId }),
	applyLayout: (items: LayoutItem[]) =>
		invoke<LayoutReport>("apply_layout", { items }),
	layoutCut: (pageId: number, rotate: Rotation) =>
		invoke<{ kind: "spread" | "single"; cut: number }>("layout_cut", {
			pageId,
			rotate,
		}),
	pageThumb: (pageId: number, rotate: Rotation, max: number) =>
		invoke<ArrayBuffer>("page_thumb", { pageId, rotate, max }),
	layoutAiStart: (
		projectId: number,
		pageIds: number[],
		providerId: ProviderId,
		model: string | null,
	) =>
		invoke<void>("layout_ai_start", { projectId, pageIds, providerId, model }),
	layoutAiCancel: () => invoke<void>("layout_ai_cancel"),
	unsplitPage: (pageId: number) => invoke<number>("unsplit_page", { pageId }),
	straightenPages: (projectId: number) =>
		invoke<StraightenReport>("straighten_pages", { projectId }),
	detectDeskew: (pageId: number) =>
		invoke<number | null>("detect_deskew", { pageId }),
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
	crosscheck: (
		pageIds: number[],
		providerId: ProviderId,
		model: string | null,
		mode: Mode,
		providerB: ProviderId,
		modelB: string | null,
		prepB: "same" | "other",
	) =>
		invoke<Run[]>("crosscheck", {
			pageIds,
			providerId,
			model,
			mode,
			providerB,
			modelB,
			prepB,
		}),
	cancelRun: (runId: number) => invoke<void>("cancel_run", { runId }),
	retryRun: (runId: number) => invoke<Run>("retry_run", { runId }),
	correct: (
		pageIds: number[],
		providerId: ProviderId,
		model: string | null,
		standard: Standard,
		reasonLang: string,
	) =>
		invoke<Run[]>("correct", {
			pageIds,
			providerId,
			model,
			standard,
			reasonLang,
		}),
	listCorrections: (pageId: number) =>
		invoke<Corrections | null>("list_corrections", { pageId }),
	applyCorrections: (pageId: number, runId: number, accepted: number[]) =>
		invoke<ApplyReport>("apply_corrections", { pageId, runId, accepted }),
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
	projectText: (
		projectId: number,
		pageBreaks: boolean,
		content: Content = "transcript",
		direction: Direction = "my-en",
	) =>
		invoke<string>("project_text", {
			projectId,
			pageBreaks,
			content,
			direction,
		}),
	exportTxt: (
		projectId: number,
		path: string,
		pageBreaks: boolean,
		zawgyi: boolean,
		content: Content,
		direction: Direction,
	) =>
		invoke<void>("export_txt", {
			projectId,
			path,
			pageBreaks,
			zawgyi,
			content,
			direction,
		}),
	exportDocx: (
		projectId: number,
		path: string,
		pageBreaks: boolean,
		font: string,
		content: Content,
		direction: Direction,
	) =>
		invoke<void>("export_docx", {
			projectId,
			path,
			pageBreaks,
			font,
			content,
			direction,
		}),
	translate: (
		pageIds: number[],
		providerId: ProviderId,
		model: string | null,
		direction: Direction,
		register: Register,
		pali: PaliHandling,
	) =>
		invoke<Run[]>("translate", {
			pageIds,
			providerId,
			model,
			direction,
			register,
			pali,
		}),
	translation: (pageId: number, direction: Direction) =>
		invoke<TranslationView | null>("translation", { pageId, direction }),
	saveTranslation: (
		pageId: number,
		direction: Direction,
		edits: { id: string; text: string }[],
	) => invoke<Translation>("save_translation", { pageId, direction, edits }),
	glossary: (projectId: number) =>
		invoke<GlossaryEntry[]>("glossary", { projectId }),
	glossaryUpsert: (
		projectId: number,
		term: string,
		translation: string,
		note: string,
	) =>
		invoke<number>("glossary_upsert", { projectId, term, translation, note }),
	glossaryUpdate: (
		id: number,
		term: string,
		translation: string,
		note: string,
	) => invoke<void>("glossary_update", { id, term, translation, note }),
	glossaryDelete: (id: number) => invoke<void>("glossary_delete", { id }),
	analyze: (
		projectId: number,
		pageIds: number[],
		task: Task,
		question: string,
		focus: string[],
		providerId: ProviderId,
		model: string | null,
		lang: string,
	) =>
		invoke<Run>("analyze", {
			projectId,
			pageIds,
			task,
			question,
			focus,
			providerId,
			model,
			lang,
		}),
	chat: (projectId: number) => invoke<Chat>("chat", { projectId }),
	newChat: (projectId: number) => invoke<number>("new_chat", { projectId }),
	exportPdf: (projectId: number, path: string, clean: boolean) =>
		invoke<void>("export_pdf", { projectId, path, clean }),
	exportEpub: (projectId: number, path: string, clean: boolean) =>
		invoke<void>("export_epub", { projectId, path, clean }),
	evalStart: (
		folder: string,
		providerId: ProviderId,
		model: string | null,
		prep: "enhance" | "none",
	) => invoke<number>("eval_start", { folder, providerId, model, prep }),
	evalCancel: () => invoke<void>("eval_cancel"),
	evalReports: () => invoke<EvalReport[]>("eval_reports"),
	evalMarkdown: (report: EvalReport) =>
		invoke<string>("eval_markdown", { report }),
	toZawgyi: (text: string) => invoke<string>("to_zawgyi", { text }),
	fromZawgyi: (text: string) => invoke<string>("from_zawgyi", { text }),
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
