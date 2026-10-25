// Pure helpers for rendering highlighted text. Offsets come from Rust as
// UTF-16 ranges, so the UI never has to segment Myanmar text itself.

export type SpanKind = "uncertain" | "warning";

export interface Span {
	start: number;
	end: number;
	kind: SpanKind;
	/** Index of the uncertainty within its block (for keyboard stepping). */
	index?: number;
	title?: string;
}

export interface Segment {
	text: string;
	spans: Span[];
}

/** Cut `text` at every span boundary; each piece lists the spans covering it. */
export function segment(text: string, spans: Span[]): Segment[] {
	const valid = spans.filter(
		(s) => s.start >= 0 && s.end <= text.length && s.start < s.end,
	);
	const cuts = new Set<number>([0, text.length]);
	for (const s of valid) {
		cuts.add(s.start);
		cuts.add(s.end);
	}
	const points = [...cuts].sort((a, b) => a - b);
	const out: Segment[] = [];
	for (let i = 0; i + 1 < points.length; i++) {
		const a = points[i] as number;
		const b = points[i + 1] as number;
		out.push({
			text: text.slice(a, b),
			spans: valid.filter((s) => s.start <= a && s.end >= b),
		});
	}
	return out;
}

export function elapsed(
	fromIso: string | null,
	toIso: string | null,
	now = Date.now(),
): string {
	if (!fromIso) return "";
	const ms = (toIso ? Date.parse(toIso) : now) - Date.parse(fromIso);
	const s = Math.max(0, Math.round(ms / 1000));
	return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
}

/** Myanmar block range, for setting lang="my" on mixed content. */
export function hasMyanmar(s: string): boolean {
	return /[က-႟ꩠ-ꩿꧠ-꧿]/.test(s);
}

export function toBase64(buf: ArrayBuffer): string {
	const bytes = new Uint8Array(buf);
	let bin = "";
	for (let i = 0; i < bytes.length; i += 0x8000) {
		bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
	}
	return btoa(bin);
}
