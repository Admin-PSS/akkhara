// Layout spike: ask a CLI provider for kind / rotation / spine of each test
// image, several images per call. Same least-privilege flags as Phase 0:
// fresh temp dir per call holding only the batch's images, no tools.
// Usage:
//   bun spike/scripts/layout-ai.ts --tag claude-sonnet --provider claude --model sonnet
//     [--test layout|flip] [--batch 8] [--concurrency 2] [--timeout 600] [--limit 0]
// --test flip asks only "upright or upside down" on full-resolution text crops;
// --test pair shows each crop both ways round and asks which panel is upright.
import {
	copyFileSync,
	existsSync,
	mkdirSync,
	mkdtempSync,
	readFileSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { exec, removeDir, unfence } from "./providers";
import { ROOT } from "./testset";

const { values: a } = parseArgs({
	options: {
		tag: { type: "string" },
		provider: { type: "string" },
		model: { type: "string" },
		effort: { type: "string" },
		test: { type: "string", default: "layout" },
		batch: { type: "string", default: "8" },
		concurrency: { type: "string", default: "2" },
		timeout: { type: "string", default: "600" },
		limit: { type: "string", default: "0" },
	},
});
if (!a.tag || !a.provider) throw new Error("--tag and --provider are required");

const flip = a.test === "flip";
const pair = a.test === "pair";
export const LAYOUT_PROMPT_VERSION = flip
	? "layout/flip-v1"
	: pair
		? "layout/pair-v1"
		: "layout/v1";
const PROMPT_DIR = join(ROOT, "src-tauri", "prompts", "layout");
const PROMPT_FILE = flip ? "flip-v1" : pair ? "pair-v1" : "v1";
const INPUT = join(
	ROOT,
	"spike",
	"layout",
	flip ? "ai-input-flip" : pair ? "ai-input-pair" : "ai-input",
);
const OUT = join(ROOT, "spike", "layout", "results", a.tag);
mkdirSync(OUT, { recursive: true });

interface Item {
	file: string;
	page: string;
	rotated: number;
	half: string | null;
}
export interface Answer {
	image: number;
	kind: string;
	rotation: number;
	spine_x: number | null;
	confident: boolean;
	note: string;
}

const manifest: Item[] = JSON.parse(
	readFileSync(join(INPUT, "manifest.json"), "utf8"),
);
// Fixed shuffle, so a rotated copy is not sent next to its upright original.
let seed = 20261029;
const rand = () => {
	seed = (seed * 1103515245 + 12345) % 2 ** 31;
	return seed / 2 ** 31;
};
const order = manifest.map((m) => ({ m, k: rand() })).sort((x, y) => x.k - y.k);
let items = order.map((o) => o.m);
if (Number(a.limit) > 0) items = items.slice(0, Number(a.limit));
const size = Number(a.batch);
const batches: Item[][] = [];
for (let i = 0; i < items.length; i += size)
	batches.push(items.slice(i, i + size));

writeFileSync(
	join(OUT, "config.json"),
	`${JSON.stringify({ provider: a.provider, model: a.model ?? null, effort: a.effort ?? null, batch: size, prompt: LAYOUT_PROMPT_VERSION }, null, 2)}\n`,
);

const prompt = (n: number) =>
	readFileSync(join(PROMPT_DIR, `${PROMPT_FILE}.md`), "utf8")
		.replace(/^<!--.*-->\n/, "")
		.replaceAll("{{COUNT}}", String(n));
const schema = readFileSync(
	join(PROMPT_DIR, `${PROMPT_FILE}.schema.json`),
	"utf8",
);

/** Accept only the expected shape, one valid entry per image. */
function validate(v: unknown, n: number): Answer[] | null {
	const pages = (v as { pages?: unknown })?.pages;
	if (!Array.isArray(pages)) return null;
	const kinds = ["spread", "single", "wrap_cover", "blank", "other"];
	const valid = (p: Answer) => {
		if (!p || !Number.isInteger(p.image) || p.image < 1 || p.image > n)
			return false;
		if (flip) return [0, 180].includes(p.rotation);
		if (pair)
			return ["A", "B"].includes((p as unknown as { upright: string }).upright);
		return (
			kinds.includes(p.kind) &&
			[0, 90, 180, 270].includes(p.rotation) &&
			(p.spine_x === null ||
				(typeof p.spine_x === "number" && p.spine_x >= 0 && p.spine_x <= 1))
		);
	};
	const ok = pages.filter(valid) as Answer[];
	return ok.length ? ok : null;
}

async function callProvider(tmp: string, files: string[]) {
	const timeoutMs = Number(a.timeout) * 1000;
	const n = files.length;
	const tools: string[] = [];
	if (a.provider === "claude") {
		const content: unknown[] = [];
		files.forEach((f, i) => {
			content.push({ type: "text", text: `Image ${i + 1}:` });
			content.push({
				type: "image",
				source: {
					type: "base64",
					media_type: "image/jpeg",
					data: readFileSync(join(tmp, f)).toString("base64"),
				},
			});
		});
		content.push({ type: "text", text: prompt(n) });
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
			JSON.stringify(JSON.parse(schema)),
		];
		if (a.model) args.push("--model", a.model);
		if (a.effort) args.push("--effort", a.effort);
		const r = await exec(args, {
			cwd: tmp,
			stdin: `${JSON.stringify({ type: "user", message: { role: "user", content } })}\n`,
			timeoutMs,
		});
		const events = r.stdout.split("\n").flatMap((l) => {
			try {
				return [JSON.parse(l)];
			} catch {
				return [];
			}
		});
		for (const ev of events)
			for (const c of ev?.message?.content ?? [])
				if (c?.type === "tool_use" && c.name !== "StructuredOutput")
					tools.push(c.name);
		const fin = events.findLast((e) => e.type === "result");
		const text = fin?.structured_output
			? JSON.stringify(fin.structured_output)
			: String(fin?.result ?? "");
		return {
			r,
			text,
			tools,
			usage: fin
				? { cost_usd: fin.total_cost_usd, duration_ms: fin.duration_ms }
				: null,
			err: fin?.is_error ? String(fin.subtype) : null,
		};
	}
	if (a.provider === "codex") {
		writeFileSync(join(tmp, "schema.json"), schema);
		const args = [
			process.env.CODEX_BIN ?? "codex",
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
			...files.flatMap((f) => ["-i", f]),
			"--output-schema",
			"schema.json",
			"-o",
			"last.json",
			"--json",
		];
		if (a.model) args.push("-m", a.model);
		if (a.effort) args.push("-c", `model_reasoning_effort="${a.effort}"`);
		args.push("-");
		const r = await exec(args, { cwd: tmp, stdin: prompt(n), timeoutMs });
		let usage: unknown = null;
		let err: string | null = null;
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
					tools.push(t);
				if (ev.type === "turn.completed") usage = ev.usage;
				if (ev.type === "turn.failed" || ev.type === "error")
					err ??= String(ev.error?.message ?? ev.message).slice(0, 300);
			} catch {}
		}
		const last = join(tmp, "last.json");
		return {
			r,
			text: existsSync(last) ? readFileSync(last, "utf8") : "",
			tools,
			usage,
			err,
		};
	}
	// copilot: no schema flag, so the schema goes into the prompt; tools are
	// removed with an allowlist naming a tool that does not exist.
	const home = mkdtempSync(join(tmpdir(), "akkhara-copilot-home-"));
	try {
		const p = `${prompt(n)}\nThe images are attached in order. Reply with only one JSON object that matches this JSON Schema, with no prose:\n${schema}`;
		const args = [
			"copilot",
			"-p",
			p,
			...files.flatMap((f) => ["--attachment", join(tmp, f)]),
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
		if (a.model) args.push("--model", a.model);
		if (a.effort) args.push("--effort", a.effort);
		const r = await exec(args, {
			cwd: tmp,
			timeoutMs,
			env: { COPILOT_HOME: home },
		});
		let answer = "";
		let usage: unknown = null;
		for (const line of r.stdout.split("\n")) {
			try {
				const ev = JSON.parse(line);
				if (ev.type === "tool.execution_start")
					tools.push(String(ev.data?.toolName));
				if (ev.type === "assistant.message" && ev.data?.content)
					answer = String(ev.data.content);
				if (ev.type === "session.usage_checkpoint" || ev.type === "result")
					usage = ev.data ?? usage;
			} catch {}
		}
		return {
			r,
			text: unfence(answer),
			tools,
			usage,
			err: answer ? null : "no answer",
		};
	} finally {
		removeDir(home);
	}
}

async function runBatch(i: number) {
	const out = join(OUT, `batch-${String(i).padStart(3, "0")}.json`);
	if (existsSync(out) && JSON.parse(readFileSync(out, "utf8")).answers) return;
	const batch = batches[i] ?? [];
	const tmp = mkdtempSync(join(tmpdir(), "akkhara-layout-"));
	const started = performance.now();
	let rec: Record<string, unknown> = {};
	try {
		const files = batch.map(
			(_, k) => `img${String(k + 1).padStart(2, "0")}.jpg`,
		);
		files.forEach((f, k) =>
			copyFileSync(join(INPUT, batch[k]?.file ?? ""), join(tmp, f)),
		);
		const { r, text, tools, usage, err } = await callProvider(tmp, files);
		let answers: Answer[] | null = null;
		try {
			answers = validate(JSON.parse(text), batch.length);
		} catch {}
		rec = {
			items: batch.map((m) => m.file),
			answers,
			error:
				err ??
				(r.killedFor || (r.code !== 0 ? `exit ${r.code}` : null)) ??
				(answers ? null : "unparsed"),
			tools,
			usage,
			raw: answers ? undefined : text.slice(0, 4000),
			stderr: answers ? undefined : r.stderr.slice(-2000),
		};
	} catch (e) {
		rec = { items: batch.map((m) => m.file), answers: null, error: String(e) };
	} finally {
		removeDir(tmp);
	}
	rec.elapsed_ms = Math.round(performance.now() - started);
	rec.prompt_version = LAYOUT_PROMPT_VERSION;
	writeFileSync(out, `${JSON.stringify(rec, null, 1)}\n`);
	console.log(
		`batch ${i + 1}/${batches.length}: ${rec.answers ? "ok" : `FAILED ${rec.error}`} in ${rec.elapsed_ms} ms${(rec.tools as string[])?.length ? ` TOOLS ${rec.tools}` : ""}`,
	);
}

const queue = batches.map((_, i) => i);
await Promise.all(
	Array.from({ length: Number(a.concurrency) }, async () => {
		for (let i = queue.shift(); i !== undefined; i = queue.shift())
			await runBatch(i);
	}),
);
