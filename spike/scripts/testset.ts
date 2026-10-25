// Shared access to the Phase 0 test set (manifest + ground truth).
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";

export const ROOT = resolve(import.meta.dir, "..", "..");
export const TESTSET = join(ROOT, "spike", "testset");

export interface Degrade {
	blur?: number;
	contrast?: number;
	sepia?: number;
	noise?: number;
	rotate?: number;
	skew?: number;
	scale?: number;
}

export interface PageSpec {
	id: string;
	category: string;
	source: "synthetic" | "real";
	status?: "needed" | "ready";
	template?: string;
	font: string;
	size: number;
	align?: string;
	dark?: boolean;
	colors?: [string, string];
	degrade?: Degrade;
	want?: string;
}

export function loadManifest(): { pages: PageSpec[] } {
	return JSON.parse(readFileSync(join(TESTSET, "manifest.json"), "utf8"));
}

export function readGt(id: string): string {
	return readFileSync(join(TESTSET, "gt", `${id}.txt`), "utf8")
		.replace(/\r\n/g, "\n")
		.replace(/\n+$/, "");
}

export function pageImage(id: string): string {
	return join(TESTSET, "pages", `${id}.png`);
}

/** Pages that have both an image and ground truth. */
export function readyPages(): PageSpec[] {
	return loadManifest().pages.filter(
		(p) => p.source === "synthetic" || p.status === "ready",
	);
}
