import { describe, expect, test } from "bun:test";
import { cer, editDistance, graphemes } from "./cer";

// These counts are the contract for the Rust port (unicode-segmentation).
describe("graphemes", () => {
	test.each([
		["ဗုဒ္ဓ", ["ဗု", "ဒ္", "ဓ"]],
		["ဓမ္မ", ["ဓ", "မ္", "မ"]],
		["သဒ္ဓါ", ["သ", "ဒ္", "ဓ", "ါ"]],
		["ကျွ", ["ကျွ"]],
		["မြှ", ["မြှ"]],
		["သင်္ချာ", ["သ", "င်္", "ချ", "ာ"]],
		// ါ ာ and း are excluded from SpacingMark in UAX #29, so they stand alone.
		["ကျောင်း", ["ကျေ", "ာ", "င်", "း"]],
		["၀၁၂၃၄၅၆၇၈၉", ["၀", "၁", "၂", "၃", "၄", "၅", "၆", "၇", "၈", "၉"]],
		["ကျွန်ုပ်", ["ကျွ", "န်ု", "ပ်"]],
	])("%s", (s, want) => {
		expect(graphemes(s)).toEqual(want);
	});
});

describe("cer", () => {
	test("identical text is zero", () => {
		expect(cer("မြန်မာစာ", "မြန်မာစာ").cer).toBe(0);
	});

	test("whitespace is ignored by default", () => {
		expect(cer("ဗုဒ္ဓံ သရဏံ\nဂစ္ဆာမိ။", "ဗုဒ္ဓံသရဏံ ဂစ္ဆာမိ။").cer).toBe(0);
		expect(cer("က ခ", "ကခ", "keep").edits).toBe(1);
	});

	test("a dropped medial is one grapheme error", () => {
		// မြှင့် vs မြင့်: the ှ belongs to the cluster, so one substitution.
		const r = cer("မြှင့်", "မြင့်");
		expect(r.edits).toBe(1);
		expect(r.refLen).toBe(graphemes("မြှင့်").length);
	});

	test("digit zero vs letter wa counts as an error", () => {
		expect(cer("၀၉", "ဝ၉").edits).toBe(1);
	});

	test("zero-width characters do not count", () => {
		expect(cer("ကခ", "က​ခ").cer).toBe(0);
	});

	test("NFC is applied to both sides", () => {
		expect(cer("é", "é").cer).toBe(0);
	});

	test("empty reference", () => {
		expect(cer("", "").cer).toBe(0);
		expect(cer("", "က").cer).toBe(1);
	});
});

test("editDistance", () => {
	expect(editDistance([..."kitten"], [..."sitting"])).toBe(3);
});
