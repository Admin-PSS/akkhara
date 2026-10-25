// Downloads the pinned PDFium build (bblanchon/pdfium-binaries, no V8/XFA, so
// PDF JavaScript can never run) into src-tauri/resources/pdfium/ and checks
// its SHA-256. Usage: bun scripts/fetch-pdfium.ts
import {
	copyFileSync,
	existsSync,
	mkdirSync,
	mkdtempSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const TAG = "chromium/8066";
// Add a platform here only with its verified hash.
const ASSETS: Record<string, { file: string; sha256: string; lib: string }> = {
	"win32-x64": {
		file: "pdfium-win-x64.tgz",
		sha256: "739a57d597d864297909cc40a2411eba728490c76a0fa25e3ea299c7f6b07020",
		lib: "bin/pdfium.dll",
	},
};

const key = `${process.platform}-${process.arch}`;
const asset = ASSETS[key];
if (!asset) {
	console.error(
		`No pinned PDFium build for ${key}. Add one to scripts/fetch-pdfium.ts.`,
	);
	process.exit(1);
}

const out = resolve(import.meta.dir, "..", "src-tauri", "resources", "pdfium");
const libName = asset.lib.split("/").pop() as string;
if (existsSync(join(out, libName))) {
	console.log(`PDFium already present in ${out}`);
	process.exit(0);
}

const url = `https://github.com/bblanchon/pdfium-binaries/releases/download/${encodeURIComponent(TAG)}/${asset.file}`;
console.log(`Downloading ${url}`);
const res = await fetch(url);
if (!res.ok) throw new Error(`download failed: ${res.status}`);
const bytes = new Uint8Array(await res.arrayBuffer());
const hash = new Bun.CryptoHasher("sha256").update(bytes).digest("hex");
if (hash !== asset.sha256) throw new Error(`SHA-256 mismatch: got ${hash}`);

const tmp = mkdtempSync(join(tmpdir(), "pdfium-"));
try {
	const archive = join(tmp, asset.file);
	writeFileSync(archive, bytes);
	// Relative paths: GNU tar would read "C:" in an absolute path as a host.
	const tar = Bun.spawnSync(["tar", "-xzf", asset.file, asset.lib, "LICENSE"], {
		cwd: tmp,
	});
	if (tar.exitCode !== 0)
		throw new Error(`tar failed: ${tar.stderr.toString()}`);
	mkdirSync(out, { recursive: true });
	copyFileSync(join(tmp, asset.lib), join(out, libName));
	copyFileSync(join(tmp, "LICENSE"), join(out, "LICENSE-pdfium-binaries.txt"));
	console.log(`PDFium ${TAG} installed in ${out}`);
} finally {
	rmSync(tmp, { recursive: true, force: true });
}
