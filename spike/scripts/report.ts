// Scores every run in spike/results/* against ground truth and writes
// spike/results/REPORT.md. Aggregates are micro-averaged: total grapheme
// edits / total reference graphemes, so long pages weigh more.
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { cer } from "./cer";
import { ROOT, readGt, readyPages } from "./testset";

const RESULTS = join(ROOT, "spike", "results");

interface Row {
	tag: string;
	page: string;
	category: string;
	ok: boolean;
	edits: number;
	editsWs: number;
	refLen: number;
	refLenWs: number;
	elapsedMs: number;
	needsReview: boolean;
	toolCalls: number;
}

const pages = readyPages();
const categoryOf = new Map(pages.map((p) => [p.id, p.category]));
const tags = readdirSync(RESULTS, { withFileTypes: true })
	.filter((d) => d.isDirectory())
	.map((d) => d.name)
	.sort();

const rows: Row[] = [];
for (const tag of tags) {
	for (const p of pages) {
		const f = join(RESULTS, tag, `${p.id}.json`);
		if (!existsSync(f)) continue;
		const r = JSON.parse(readFileSync(f, "utf8"));
		const gt = readGt(p.id);
		// A failed run scores as if it returned nothing (CER 100%).
		const hyp = r.ok ? r.text : "";
		const s = cer(gt, hyp, "strip");
		const w = cer(gt, hyp, "collapse");
		rows.push({
			tag,
			page: p.id,
			category: p.category,
			ok: r.ok,
			edits: s.edits,
			editsWs: w.edits,
			refLen: s.refLen,
			refLenWs: w.refLen,
			elapsedMs: r.elapsedMs,
			needsReview: r.needsReview,
			toolCalls: r.toolCalls?.length ?? 0,
		});
	}
}

const pct = (n: number, d: number) =>
	d === 0 ? "–" : `${((100 * n) / d).toFixed(1)}%`;
const agg = (rs: Row[]) =>
	pct(
		rs.reduce((s, r) => s + r.edits, 0),
		rs.reduce((s, r) => s + r.refLen, 0),
	);
const aggWs = (rs: Row[]) =>
	pct(
		rs.reduce((s, r) => s + r.editsWs, 0),
		rs.reduce((s, r) => s + r.refLenWs, 0),
	);
const median = (xs: number[]) => {
	const s = [...xs].sort((a, b) => a - b);
	return s.length ? (s[Math.floor(s.length / 2)] ?? 0) : 0;
};
const categories = [...new Set(pages.map((p) => p.category))];

const lines: string[] = [];
lines.push("# Phase 0 results", "");
lines.push(
	"Grapheme CER (UAX #29 clusters, NFC). **CER** ignores whitespace; **CER+ws** collapses whitespace runs to one space and counts it. Failed runs count as empty output. Aggregates are total edits / total reference graphemes.",
	"",
);
lines.push("## Overall", "");
lines.push(
	"| Config | Pages | Failed | Needs review | Tool calls | CER | CER+ws | Median time |",
);
lines.push("|---|---|---|---|---|---|---|---|");
for (const tag of tags) {
	const rs = rows.filter((r) => r.tag === tag);
	if (!rs.length) continue;
	const cfg = JSON.parse(
		readFileSync(join(RESULTS, tag, "config.json"), "utf8"),
	);
	const desc = [
		cfg.provider,
		cfg.model,
		cfg.effort,
		cfg.prep !== "none" ? `prep=${cfg.prep}` : "",
	]
		.filter(Boolean)
		.join(" ");
	lines.push(
		`| \`${tag}\` (${desc}) | ${rs.length} | ${rs.filter((r) => !r.ok).length} | ${rs.filter((r) => r.needsReview).length} | ${rs.reduce((s, r) => s + r.toolCalls, 0)} | **${agg(rs)}** | ${aggWs(rs)} | ${(median(rs.map((r) => r.elapsedMs)) / 1000).toFixed(1)}s |`,
	);
}
lines.push("", "## CER by category", "");
lines.push(`| Config | ${categories.join(" | ")} |`);
lines.push(`|---|${categories.map(() => "---").join("|")}|`);
for (const tag of tags) {
	const rs = rows.filter((r) => r.tag === tag);
	if (!rs.length) continue;
	lines.push(
		`| \`${tag}\` | ${categories.map((c) => agg(rs.filter((r) => r.category === c))).join(" | ")} |`,
	);
}
lines.push("", "## CER by page", "");
lines.push(`| Page | ${tags.map((t) => `\`${t}\``).join(" | ")} |`);
lines.push(`|---|${tags.map(() => "---").join("|")}|`);
for (const p of pages) {
	const cells = tags.map((t) => {
		const r = rows.find((x) => x.tag === t && x.page === p.id);
		if (!r) return "";
		return r.ok ? pct(r.edits, r.refLen) : "fail";
	});
	lines.push(`| ${p.id} (${categoryOf.get(p.id)}) | ${cells.join(" | ")} |`);
}
lines.push("");
writeFileSync(join(RESULTS, "REPORT.md"), lines.join("\n"));
console.log(lines.join("\n"));
