// Grapheme-level character error rate (CER).
// Graphemes are Unicode extended grapheme clusters (UAX #29), the same unit
// the Rust app will use via `unicode-segmentation`. Note that UAX #29 treats
// the Myanmar virama U+1039 as Extend, so a stack like ဒ္ဓ is two clusters
// (ဒ္ + ဓ), kinzi င်္ attaches to its base, and medials and most vowel signs
// attach to the preceding consonant. ါ ာ and း are excluded from SpacingMark,
// so they are clusters of their own (ကျောင်း = ကျေ|ာ|င်|း).

const segmenter = new Intl.Segmenter("my", { granularity: "grapheme" });
// ZWSP, ZWNJ, ZWJ, word joiner, BOM.
// biome-ignore lint/suspicious/noMisleadingCharacterClass: each mark is removed on its own, ZWJ included.
const INVISIBLE = /[\u200B-\u200D\u2060\uFEFF]/g;

export function graphemes(s: string): string[] {
	return Array.from(segmenter.segment(s), (x) => x.segment);
}

export type WsMode = "keep" | "collapse" | "strip";

/** NFC, unify line endings, then handle whitespace per mode. */
export function normalizeForCer(s: string, ws: WsMode): string {
	let t = s.normalize("NFC").replace(/\r\n?/g, "\n");
	// Zero-width space/joiners are invisible; they never count as content.
	t = t.replace(INVISIBLE, "");
	if (ws === "collapse") t = t.replace(/\s+/g, " ").trim();
	if (ws === "strip") t = t.replace(/\s+/g, "");
	return t;
}

export function editDistance<T>(a: T[], b: T[]): number {
	const n = b.length;
	let prev = Array.from({ length: n + 1 }, (_, j) => j);
	let cur = new Array<number>(n + 1).fill(0);
	for (let i = 1; i <= a.length; i++) {
		cur[0] = i;
		for (let j = 1; j <= n; j++) {
			const sub = (prev[j - 1] ?? 0) + (a[i - 1] === b[j - 1] ? 0 : 1);
			cur[j] = Math.min((prev[j] ?? 0) + 1, (cur[j - 1] ?? 0) + 1, sub);
		}
		[prev, cur] = [cur, prev];
	}
	return prev[n] ?? 0;
}

export interface CerResult {
	cer: number;
	edits: number;
	refLen: number;
	hypLen: number;
}

/**
 * CER = edit distance / reference length, in grapheme clusters.
 * Default "strip" ignores whitespace: Burmese spacing between phrases is a
 * stylistic choice, and line wrapping differs between providers.
 */
export function cer(ref: string, hyp: string, ws: WsMode = "strip"): CerResult {
	const r = graphemes(normalizeForCer(ref, ws));
	const h = graphemes(normalizeForCer(hyp, ws));
	const edits = editDistance(r, h);
	return {
		cer: r.length === 0 ? (h.length === 0 ? 0 : 1) : edits / r.length,
		edits,
		refLen: r.length,
		hypLen: h.length,
	};
}
