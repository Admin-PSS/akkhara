// Scores layout-ai.ts runs against spike/layout/labels.json and writes
// spike/layout/results/REPORT.md.
// Usage: bun spike/scripts/layout-score.ts claude-sonnet codex-luna ...
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ROOT } from "./testset";

const L = join(ROOT, "spike", "layout");
const labels = JSON.parse(readFileSync(join(L, "labels.json"), "utf8"))
	.pages as Record<string, { kind: string; detector_cut?: number }>;
const manifest = JSON.parse(
	readFileSync(join(L, "ai-input", "manifest.json"), "utf8"),
) as {
	file: string;
	page: string;
	rotated: number;
	half: string | null;
}[];

interface Ans {
	kind: string;
	rotation: number;
	spine_x: number | null;
	confident: boolean;
	note: string;
}

const pct = (a: number, b: number) =>
	b ? `${((100 * a) / b).toFixed(1)}%` : "-";
const q = (v: number[], p: number) => {
	const s = [...v].sort((x, y) => x - y);
	return s[Math.round((s.length - 1) * p)] ?? Number.NaN;
};

const lines: string[] = [
	"# Layout check spike: results",
	"",
	`Generated ${new Date().toISOString().slice(0, 10)} by \`bun spike/scripts/layout-score.ts\`. ${manifest.length} test images: 275 pages as scanned, 39 spreads and 39 half pages turned 90/180/270 degrees. Truth: \`spike/layout/labels.json\`; spine error is measured against the local detector's cut, which was checked by eye (see \`dev/spike-layout.md\`).`,
	"",
];
const rows: string[][] = [];
const details: string[] = [];

for (const tag of process.argv.slice(2)) {
	const dir = join(L, "results", tag);
	if (!existsSync(dir)) continue;
	const got = new Map<string, Ans>();
	let calls = 0;
	let failed = 0;
	let cost = 0;
	let ms = 0;
	const tools = new Set<string>();
	for (const f of readdirSync(dir).filter((f) => f.startsWith("batch-"))) {
		const b = JSON.parse(readFileSync(join(dir, f), "utf8"));
		calls++;
		ms += b.elapsed_ms ?? 0;
		cost += b.usage?.cost_usd ?? 0;
		for (const t of b.tools ?? []) tools.add(t);
		if (!b.answers) {
			failed++;
			continue;
		}
		for (const a of b.answers as (Ans & { image: number })[]) {
			const file = b.items[a.image - 1];
			if (file && !got.has(file)) got.set(file, a);
		}
	}
	let answered = 0;
	let kindOk = 0;
	let kindN = 0;
	let upright = 0;
	let falseRot = 0;
	let rotN = 0;
	let rotOk = 0;
	const rotBy: Record<string, [number, number]> = {};
	let wrongConfident = 0;
	let wrong = 0;
	let flaggedWrong = 0;
	const spineErr: number[] = [];
	const misses: string[] = [];
	for (const m of manifest) {
		const a = got.get(m.file);
		if (!a) continue;
		answered++;
		const lab = labels[m.page];
		if (!lab) continue;
		const truthKind = m.half ? "single" : lab.kind;
		let bad = false;
		kindN++;
		if (a.kind === truthKind) kindOk++;
		else {
			bad = true;
			misses.push(
				`${m.file}: kind ${a.kind} (truth ${truthKind})${a.confident ? "" : " [not confident]"}`,
			);
		}
		if (m.rotated === 0) {
			upright++;
			if (a.rotation !== 0) {
				falseRot++;
				bad = true;
				misses.push(
					`${m.file}: rotation ${a.rotation} (truth 0)${a.confident ? "" : " [not confident]"}`,
				);
			}
		} else {
			rotN++;
			const key = `${m.half ? "half" : "spread"} ${m.rotated}`;
			const slot = rotBy[key] ?? [0, 0];
			rotBy[key] = slot;
			slot[1]++;
			if (a.rotation === m.rotated) {
				rotOk++;
				slot[0]++;
			} else {
				bad = true;
				misses.push(
					`${m.file}: rotation ${a.rotation} (truth ${m.rotated})${a.confident ? "" : " [not confident]"}`,
				);
			}
		}
		if (bad) {
			wrong++;
			if (a.confident) wrongConfident++;
			else flaggedWrong++;
		}
		const cut = lab.detector_cut;
		if (
			!m.half &&
			truthKind === "spread" &&
			a.kind === "spread" &&
			a.spine_x !== null &&
			cut !== undefined
		)
			spineErr.push(Math.abs(a.spine_x - cut) * 100);
	}
	const within2 = spineErr.filter((e) => e <= 2).length;
	rows.push([
		tag,
		`${answered}/${manifest.length}`,
		pct(kindOk, kindN),
		pct(falseRot, upright),
		`${rotOk}/${rotN} (${pct(rotOk, rotN)})`,
		`${q(spineErr, 0.5).toFixed(1)} / ${q(spineErr, 0.9).toFixed(1)} / ${Math.max(...spineErr).toFixed(1)}`,
		pct(within2, spineErr.length),
		`${wrongConfident} of ${wrong}`,
		cost ? `$${cost.toFixed(2)}` : "subscription",
		`${(ms / 60000).toFixed(1)} min, ${calls} calls${failed ? `, ${failed} failed` : ""}`,
		tools.size ? [...tools].join(" ") : "none",
	]);
	details.push(`## ${tag}`, "");
	details.push(
		`Rotation by case: ${Object.entries(rotBy)
			.sort()
			.map(([k, [o, n]]) => `${k}: ${o}/${n}`)
			.join(
				", ",
			)}. Wrong answers flagged "not confident": ${flaggedWrong} of ${wrong}.`,
		"",
	);
	const covers = ["b1/p001", "b1/p189", "b2/p001"].map((p) => {
		const a = got.get(`${p.replace("/", "-")}.jpg`);
		return `${p} → ${a ? `${a.kind}${a.note ? ` ("${a.note}")` : ""}` : "no answer"}`;
	});
	details.push(`Covers: ${covers.join("; ")}.`, "");
	if (misses.length)
		details.push("Mistakes:", "", ...misses.map((m) => `- ${m}`), "");
}

lines.push(
	"| Run | Answered | Kind correct | Upright pages wrongly rotated | Turned images: rotation correct | Spine error, % width (median / 90th / max) | Spine within 2% | Mistakes marked confident | Cost | Time | Tools used |",
	"|---|---|---|---|---|---|---|---|---|---|---|",
	...rows.map((r) => `| ${r.join(" | ")} |`),
	"",
	...details,
);
writeFileSync(join(L, "results", "REPORT.md"), `${lines.join("\n")}\n`);
console.log(lines.slice(0, 8 + rows.length).join("\n"));
