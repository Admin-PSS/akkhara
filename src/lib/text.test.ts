import { describe, expect, test } from "bun:test";
import { en } from "./i18n/en";
import { my } from "./i18n/my";
import { elapsed, hasMyanmar, segment, toBase64 } from "./text";

describe("segment", () => {
	test("splits around an uncertain stacked consonant without breaking it", () => {
		// Rust sends UTF-16 offsets covering the whole cluster ဒ္ဓံ.
		const text = "ဗုဒ္ဓံ သရဏံ";
		const start = "ဗု".length;
		const end = "ဗုဒ္ဓံ".length;
		const segs = segment(text, [{ start, end, kind: "uncertain", index: 0 }]);
		expect(segs.map((s) => s.text)).toEqual(["ဗု", "ဒ္ဓံ", " သရဏံ"]);
		expect(segs[1]?.spans[0]?.kind).toBe("uncertain");
		expect(segs.map((s) => s.text).join("")).toBe(text);
	});

	test("overlapping spans and invalid ranges", () => {
		const segs = segment("ကျွန်ုပ်", [
			{ start: 0, end: 4, kind: "uncertain" },
			{ start: 2, end: 8, kind: "warning" },
			{ start: 5, end: 99, kind: "warning" },
		]);
		expect(segs.map((s) => s.text).join("")).toBe("ကျွန်ုပ်");
		expect(segs.find((s) => s.spans.length === 2)?.text).toBe("ွန");
	});

	test("no spans gives the whole text", () => {
		expect(segment("မြန်မာ", [])).toEqual([{ text: "မြန်မာ", spans: [] }]);
		expect(segment("", [])).toEqual([]);
	});
});

test("elapsed", () => {
	expect(elapsed("2026-01-01T00:00:00Z", "2026-01-01T00:01:05Z")).toBe("1m 5s");
	expect(elapsed(null, null)).toBe("");
});

test("hasMyanmar", () => {
	expect(hasMyanmar("No Smoking")).toBe(false);
	expect(hasMyanmar("Wi-Fi ချိတ်ဆက်ရန်")).toBe(true);
});

test("toBase64", () => {
	expect(toBase64(new TextEncoder().encode("ဓမ္မ").buffer as ArrayBuffer)).toBe(
		Buffer.from("ဓမ္မ").toString("base64"),
	);
});

test("Burmese catalog has every key and the same placeholders", () => {
	const ph = (s: string) =>
		[...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
	for (const k of Object.keys(en) as (keyof typeof en)[]) {
		expect(my[k]).toBeTruthy();
		expect(ph(my[k])).toEqual(ph(en[k]));
	}
});
