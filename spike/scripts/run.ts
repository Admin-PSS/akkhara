// Runs one provider configuration over the test set.
// Usage:
//   bun spike/scripts/run.ts --tag claude-sonnet --provider claude --model sonnet
//     [--effort low] [--mode auto|print|...] [--prep none|enhance]
//     [--pages 0] [--concurrency 3] [--timeout 300] [--force]
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { cer } from "./cer";
import { type Mode, type Prep, type Provider, runProvider } from "./providers";
import { type PageSpec, ROOT, pageImage, readGt, readyPages } from "./testset";

const { values: a } = parseArgs({
	options: {
		tag: { type: "string" },
		provider: { type: "string" },
		model: { type: "string" },
		effort: { type: "string" },
		mode: { type: "string", default: "auto" },
		prep: { type: "string", default: "none" },
		pages: { type: "string", default: "" },
		concurrency: { type: "string", default: "3" },
		timeout: { type: "string", default: "300" },
		force: { type: "boolean", default: false },
	},
});
if (!a.tag || !a.provider) throw new Error("--tag and --provider are required");

const modeFor = (p: PageSpec): Mode => {
	if (a.mode !== "auto") return a.mode as Mode;
	const byCategory: Record<string, Mode> = {
		screenshot: "screenshot",
		sign: "sign",
		old_print_sim: "old_print",
		zawgyi_era_scan: "old_print",
		handwriting: "handwriting",
	};
	return byCategory[p.category] ?? "print";
};

const outDir = join(ROOT, "spike", "results", a.tag);
mkdirSync(join(outDir, "raw"), { recursive: true });
const config = {
	provider: a.provider,
	model: a.model ?? null,
	effort: a.effort ?? null,
	mode: a.mode,
	prep: a.prep,
};
writeFileSync(
	join(outDir, "config.json"),
	`${JSON.stringify(config, null, 2)}\n`,
);

const queue = readyPages().filter((p) => p.id.startsWith(a.pages ?? ""));
let done = 0;

async function worker() {
	for (let p = queue.shift(); p; p = queue.shift()) {
		const out = join(outDir, `${p.id}.json`);
		if (existsSync(out) && !a.force) {
			done++;
			continue;
		}
		const mode = modeFor(p);
		const r = await runProvider({
			provider: a.provider as Provider,
			model: a.model,
			effort: a.effort,
			mode,
			prep: a.prep as Prep,
			imagePath: pageImage(p.id),
			timeoutMs: Number(a.timeout) * 1000,
		});
		writeFileSync(join(outDir, "raw", `${p.id}.stdout.txt`), r.raw);
		writeFileSync(join(outDir, "raw", `${p.id}.stderr.txt`), r.stderr);
		const { raw: _raw, stderr: _stderr, ...keep } = r;
		writeFileSync(
			out,
			`${JSON.stringify({ page: p.id, ...config, mode, ...keep }, null, 2)}\n`,
		);
		done++;
		const score = r.ok
			? `CER ${(cer(readGt(p.id), r.text).cer * 100).toFixed(1)}%`
			: `ERROR ${r.error}`;
		const tools = r.toolCalls.length ? ` tools=${r.toolCalls.join(",")}` : "";
		console.log(
			`[${done}] ${a.tag} ${p.id} ${(r.elapsedMs / 1000).toFixed(1)}s ${score}${r.needsReview ? " needs_review" : ""}${tools}`,
		);
	}
}

await Promise.all(Array.from({ length: Number(a.concurrency) }, worker));
