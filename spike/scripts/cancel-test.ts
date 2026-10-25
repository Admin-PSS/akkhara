// Checks that cancelling a run kills the whole process tree and removes the
// temp dir. Usage: bun spike/scripts/cancel-test.ts claude|codex [delaySec]
import { existsSync } from "node:fs";
import { type Provider, runProvider } from "./providers";
import { pageImage } from "./testset";

const provider = (process.argv[2] ?? "claude") as Provider;
const delayMs = Number(process.argv[3] ?? "4") * 1000;
const image = provider === "claude" ? "claude.exe" : "codex.exe";

function pids(): Set<string> {
	const out = Bun.spawnSync([
		"tasklist",
		"/FO",
		"CSV",
		"/NH",
		"/FI",
		`IMAGENAME eq ${image}`,
	]).stdout.toString();
	return new Set(
		out
			.split("\n")
			.map((l) => l.split('","')[1])
			.filter((x): x is string => !!x),
	);
}

const before = pids();
const ctrl = new AbortController();
let tempDir = "";
const t0 = performance.now();
setTimeout(() => ctrl.abort(), delayMs);
const r = await runProvider({
	provider,
	model: provider === "claude" ? "sonnet" : process.env.CODEX_MODEL,
	mode: "print",
	prep: "none",
	imagePath: pageImage("13-mixed-vocab"),
	timeoutMs: 120_000,
	signal: ctrl.signal,
	onTempDir: (d) => {
		tempDir = d;
	},
});
const returnedAfter = Math.round(performance.now() - t0);
await Bun.sleep(1500);
const leaked = [...pids()].filter((p) => !before.has(p));

const checks = {
	errorIsCancel: r.error === "cancel",
	noPartialText: r.text === "" && r.parsed === null,
	tempDirRemoved: tempDir !== "" && !existsSync(tempDir),
	noLeakedProcesses: leaked.length === 0,
};
console.log(
	JSON.stringify(
		{
			provider,
			returnedAfterMs: returnedAfter,
			error: r.error,
			leaked,
			checks,
		},
		null,
		2,
	),
);
process.exit(Object.values(checks).every(Boolean) ? 0 : 1);
