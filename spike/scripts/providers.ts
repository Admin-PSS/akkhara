// Phase 0 provider adapters: Claude Code CLI, Codex CLI, GitHub Copilot CLI,
// Tesseract baseline.
// Each run gets a fresh temp dir holding only what it needs, and the dir is
// removed on success, failure, timeout and cancel. These are the exact flags
// the Rust adapters in Phase 1 should reproduce.
import {
	existsSync,
	mkdtempSync,
	readFileSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import sharp from "sharp";
import { ROOT } from "./testset";

export type Provider = "claude" | "codex" | "copilot" | "tesseract";
export type Mode =
	| "print"
	| "old_print"
	| "handwriting"
	| "sign"
	| "screenshot";
export type Prep = "none" | "enhance";

export const PROMPT_VERSION = "transcribe/v1";
const PROMPT_DIR = join(ROOT, "src-tauri", "prompts", "transcribe");
const MAX_OUTPUT_BYTES = 8 * 1024 * 1024;

export interface RunRequest {
	provider: Provider;
	model?: string;
	effort?: string;
	mode: Mode;
	prep: Prep;
	imagePath: string;
	timeoutMs: number;
	signal?: AbortSignal;
	/** Called with the temp dir as soon as it exists (used by the cancel test). */
	onTempDir?: (dir: string) => void;
}

export interface Block {
	id: string;
	kind: string;
	text: string;
	region: { x: number; y: number; w: number; h: number } | null;
	uncertain: { start: number; end: number; alternatives: string[] }[];
	illegible: boolean;
}

export interface Transcription {
	page_language: string[];
	script_encoding_seen: string;
	blocks: Block[];
	notes: string;
}

export interface RunResult {
	ok: boolean;
	text: string;
	parsed: Transcription | null;
	needsReview: boolean;
	error: string | null;
	elapsedMs: number;
	promptVersion: string;
	toolCalls: string[];
	usage: unknown;
	raw: string;
	stderr: string;
}

export function buildPrompt(mode: Mode): string {
	const template = readFileSync(join(PROMPT_DIR, "v1.md"), "utf8");
	const modes = JSON.parse(
		readFileSync(join(PROMPT_DIR, "modes.json"), "utf8"),
	);
	return template
		.replace(/^<!--.*-->\n/, "")
		.replace("{{MODE_RULES}}", modes[mode]);
}

export function schemaText(): string {
	return readFileSync(join(PROMPT_DIR, "v1.schema.json"), "utf8");
}

/** Accept only the expected shape; anything else is treated as unparsed. */
export function validate(v: unknown): Transcription | null {
	if (!v || typeof v !== "object") return null;
	const o = v as Record<string, unknown>;
	if (!Array.isArray(o.blocks)) return null;
	for (const b of o.blocks) {
		if (!b || typeof b !== "object") return null;
		const blk = b as Record<string, unknown>;
		if (typeof blk.text !== "string" || typeof blk.id !== "string") return null;
		if (blk.uncertain !== undefined && !Array.isArray(blk.uncertain))
			return null;
	}
	return o as unknown as Transcription;
}

export function blocksToText(t: Transcription): string {
	return t.blocks.map((b) => b.text).join("\n");
}

async function prepareImage(src: string, dest: string, prep: Prep) {
	if (prep === "none") {
		writeFileSync(dest, readFileSync(src));
		return;
	}
	const img = sharp(src);
	const meta = await img.metadata();
	const width = meta.width ?? 0;
	let p = img.grayscale().normalise();
	if (width > 0 && width < 1600)
		p = p.resize({ width: width * 2, kernel: "lanczos3" });
	await p.sharpen().png().toFile(dest);
}

function killTree(pid: number) {
	if (process.platform === "win32") {
		Bun.spawnSync(["taskkill", "/PID", String(pid), "/T", "/F"], {
			stdout: "ignore",
			stderr: "ignore",
		});
	} else {
		try {
			process.kill(-pid, "SIGKILL");
		} catch {
			process.kill(pid, "SIGKILL");
		}
	}
}

interface ExecResult {
	code: number | null;
	stdout: string;
	stderr: string;
	killedFor: "timeout" | "cancel" | "output_cap" | null;
}

export async function exec(
	cmd: string[],
	opts: {
		cwd: string;
		stdin?: string;
		timeoutMs: number;
		signal?: AbortSignal;
		env?: Record<string, string>;
	},
): Promise<ExecResult> {
	const proc = Bun.spawn(cmd, {
		cwd: opts.cwd,
		stdin: opts.stdin === undefined ? "ignore" : "pipe",
		stdout: "pipe",
		stderr: "pipe",
		env: { ...process.env, NO_COLOR: "1", ...opts.env },
	});
	let killedFor: ExecResult["killedFor"] = null;
	const kill = (why: NonNullable<ExecResult["killedFor"]>) => {
		if (killedFor) return;
		killedFor = why;
		killTree(proc.pid);
	};
	const timer = setTimeout(() => kill("timeout"), opts.timeoutMs);
	const onAbort = () => kill("cancel");
	if (opts.signal?.aborted) onAbort();
	opts.signal?.addEventListener("abort", onAbort);

	if (opts.stdin !== undefined && proc.stdin) {
		proc.stdin.write(opts.stdin);
		await proc.stdin.end();
	}
	const readCapped = async (stream: ReadableStream<Uint8Array>) => {
		const chunks: Uint8Array[] = [];
		let total = 0;
		for await (const c of stream) {
			total += c.byteLength;
			if (total > MAX_OUTPUT_BYTES) {
				kill("output_cap");
				break;
			}
			chunks.push(c);
		}
		// Decode as UTF-8 explicitly; never rely on the Windows console code page.
		return new TextDecoder("utf-8").decode(Buffer.concat(chunks));
	};
	const [stdout, stderr] = await Promise.all([
		readCapped(proc.stdout),
		readCapped(proc.stderr),
	]);
	const code = await proc.exited;
	clearTimeout(timer);
	opts.signal?.removeEventListener("abort", onAbort);
	return { code, stdout, stderr, killedFor };
}

export function removeDir(dir: string) {
	// Windows can hold a handle briefly after a killed process exits.
	for (let i = 0; i < 10; i++) {
		try {
			rmSync(dir, { recursive: true, force: true });
			if (!existsSync(dir)) return;
		} catch {}
		Bun.sleepSync(200);
	}
	throw new Error(`could not remove temp dir ${dir}`);
}

export async function runProvider(req: RunRequest): Promise<RunResult> {
	const started = performance.now();
	const tmp = mkdtempSync(join(tmpdir(), "akkhara-run-"));
	req.onTempDir?.(tmp);
	const result: RunResult = {
		ok: false,
		text: "",
		parsed: null,
		needsReview: false,
		error: null,
		elapsedMs: 0,
		promptVersion: req.provider === "tesseract" ? "none" : PROMPT_VERSION,
		toolCalls: [],
		usage: null,
		raw: "",
		stderr: "",
	};
	try {
		const image = join(tmp, "page.png");
		await prepareImage(req.imagePath, image, req.prep);
		const r =
			req.provider === "claude"
				? await runClaude(req, tmp, image, result)
				: req.provider === "codex"
					? await runCodex(req, tmp, result)
					: req.provider === "copilot"
						? await runCopilot(req, tmp, image, result)
						: await runTesseract(req, tmp, result);
		result.raw = r.stdout;
		result.stderr = r.stderr.slice(-4000);
		if (r.killedFor) {
			result.error = r.killedFor;
		} else if (r.code !== 0 && !result.error) {
			result.error = `exit ${r.code}`;
		}
		result.ok = result.error === null;
	} catch (e) {
		result.error = e instanceof Error ? e.message : String(e);
	} finally {
		removeDir(tmp);
		result.elapsedMs = Math.round(performance.now() - started);
	}
	return result;
}

function acceptJson(text: string, result: RunResult) {
	let parsed: Transcription | null = null;
	try {
		parsed = validate(JSON.parse(text));
	} catch {}
	if (parsed) {
		result.parsed = parsed;
		result.text = blocksToText(parsed);
	} else {
		// Keep the run, flag it; Phase 1 adds one repair retry before this.
		result.needsReview = true;
		result.text = text;
	}
}

async function runClaude(
	req: RunRequest,
	tmp: string,
	image: string,
	result: RunResult,
) {
	const message = {
		type: "user",
		message: {
			role: "user",
			content: [
				{
					type: "image",
					source: {
						type: "base64",
						media_type: "image/png",
						data: readFileSync(image).toString("base64"),
					},
				},
				{ type: "text", text: buildPrompt(req.mode) },
			],
		},
	};
	const args = [
		"claude",
		"-p",
		"--input-format",
		"stream-json",
		"--output-format",
		"stream-json",
		"--verbose",
		"--tools",
		"",
		"--safe-mode",
		"--strict-mcp-config",
		"--no-session-persistence",
		"--permission-prompts",
		"none",
		"--json-schema",
		JSON.stringify(JSON.parse(schemaText())),
	];
	if (req.model) args.push("--model", req.model);
	if (req.effort) args.push("--effort", req.effort);
	const r = await exec(args, {
		cwd: tmp,
		stdin: `${JSON.stringify(message)}\n`,
		timeoutMs: req.timeoutMs,
		signal: req.signal,
	});
	const events = r.stdout
		.split("\n")
		.filter((l) => l.trim())
		.flatMap((l) => {
			try {
				return [JSON.parse(l)];
			} catch {
				return [];
			}
		});
	for (const ev of events) {
		for (const c of ev?.message?.content ?? []) {
			if (c?.type === "tool_use" && c.name !== "StructuredOutput")
				result.toolCalls.push(c.name);
		}
	}
	const final = events.findLast((e) => e.type === "result");
	if (!final) {
		result.error ??= "no result event";
		return r;
	}
	result.usage = {
		cost_usd: final.total_cost_usd,
		usage: final.usage,
		duration_ms: final.duration_ms,
	};
	if (final.is_error) {
		result.error = `claude: ${final.subtype} ${String(final.result ?? "").slice(0, 300)}`;
		return r;
	}
	if (final.structured_output)
		acceptJson(JSON.stringify(final.structured_output), result);
	else acceptJson(String(final.result ?? ""), result);
	return r;
}

/** Strip one surrounding ```json fence; Copilot adds it on every answer. */
export function unfence(text: string): string {
	const m = text.trim().match(/^```(?:json)?\s*\n([\s\S]*?)\n?```$/);
	return m?.[1] ?? text.trim();
}

// Copilot has no schema flag, so the schema goes into the prompt. Tools:
// `--available-tools=` (empty) does NOT remove them (it ran a shell command
// in the spike); an allowlist naming a tool that does not exist does. A
// fresh COPILOT_HOME keeps the user's plugins, skills and hooks out and
// holds the session files Copilot writes; it is deleted after the run.
async function runCopilot(
	req: RunRequest,
	tmp: string,
	image: string,
	result: RunResult,
) {
	const home = mkdtempSync(join(tmpdir(), "akkhara-copilot-home-"));
	try {
		const prompt = `${buildPrompt(req.mode)}

The page image is attached. Reply with only one JSON object that matches this JSON Schema, with no prose:
${schemaText()}`;
		const args = [
			"copilot",
			"-p",
			prompt,
			"--attachment",
			image,
			"--available-tools=akkhara_no_tools",
			"--disable-builtin-mcps",
			"--no-custom-instructions",
			"--disallow-temp-dir",
			"--no-auto-update",
			"--output-format",
			"json",
			"--stream",
			"off",
			"--no-color",
			"--log-level",
			"none",
		];
		if (req.model) args.push("--model", req.model);
		if (req.effort) args.push("--effort", req.effort);
		const r = await exec(args, {
			cwd: tmp,
			timeoutMs: req.timeoutMs,
			signal: req.signal,
			env: { COPILOT_HOME: home },
		});
		let answer = "";
		for (const line of r.stdout.split("\n")) {
			let ev: { type?: string; data?: Record<string, unknown> };
			try {
				ev = JSON.parse(line);
			} catch {
				continue;
			}
			if (ev.type === "tool.execution_start")
				result.toolCalls.push(String(ev.data?.toolName));
			if (ev.type === "assistant.message" && ev.data?.content)
				answer = String(ev.data.content);
			if (ev.type === "session.usage_checkpoint" || ev.type === "result")
				result.usage = ev.data ?? result.usage;
		}
		if (r.code === 0 && !r.killedFor) {
			if (!answer) result.error = "copilot: no answer";
			else acceptJson(unfence(answer), result);
		}
		return r;
	} finally {
		removeDir(home);
	}
}

async function runCodex(req: RunRequest, tmp: string, result: RunResult) {
	writeFileSync(join(tmp, "schema.json"), schemaText());
	const bin = process.env.CODEX_BIN ?? "codex";
	const args = [
		bin,
		"exec",
		"--skip-git-repo-check",
		"--ephemeral",
		"--ignore-user-config",
		"--ignore-rules",
		"--sandbox",
		"read-only",
		"-C",
		tmp,
		"-c",
		'web_search="disabled"',
		"--disable",
		"shell_tool",
		"--disable",
		"unified_exec",
		"--disable",
		"apps",
		"--disable",
		"image_generation",
		"--disable",
		"browser_use",
		"--disable",
		"computer_use",
		"-i",
		"page.png",
		"--output-schema",
		"schema.json",
		"-o",
		"last.json",
		"--json",
	];
	if (req.model) args.push("-m", req.model);
	if (req.effort) args.push("-c", `model_reasoning_effort="${req.effort}"`);
	args.push("-");
	const r = await exec(args, {
		cwd: tmp,
		stdin: buildPrompt(req.mode),
		timeoutMs: req.timeoutMs,
		signal: req.signal,
	});
	for (const line of r.stdout.split("\n")) {
		try {
			const ev = JSON.parse(line);
			const t = ev?.item?.type;
			if (
				ev.type === "item.started" &&
				t &&
				t !== "agent_message" &&
				t !== "reasoning"
			)
				result.toolCalls.push(t);
			if (ev.type === "turn.completed") result.usage = ev.usage;
			if (ev.type === "turn.failed" || ev.type === "error")
				result.error ??= `codex: ${ev.error?.message ?? ev.message}`.slice(
					0,
					400,
				);
		} catch {}
	}
	const last = join(tmp, "last.json");
	if (existsSync(last)) acceptJson(readFileSync(last, "utf8"), result);
	else result.error ??= "codex wrote no last message";
	return r;
}

async function runTesseract(req: RunRequest, tmp: string, result: RunResult) {
	const r = await exec(["tesseract", "page.png", "stdout", "-l", "mya+eng"], {
		cwd: tmp,
		timeoutMs: req.timeoutMs,
		signal: req.signal,
	});
	result.text = r.stdout.trim();
	return r;
}
