// Renders synthetic test pages from ground-truth text with headless Chrome.
// Chrome shapes Myanmar with HarfBuzz, so the image shows exactly gt/<id>.txt.
// Usage: bun spike/scripts/render.ts [page-id-prefix]
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import puppeteer from "puppeteer-core";
import { type PageSpec, ROOT, loadManifest, readGt } from "./testset";

const CHROME =
	process.env.CHROME_PATH ??
	"C:/Program Files/Google/Chrome/Application/chrome.exe";
const FONT_DIR = join(ROOT, "spike", "fonts");
const OUT_DIR = join(ROOT, "spike", "testset", "pages");

const fontFile: Record<string, string> = {
	noto: "NotoSansMyanmar-Regular.ttf",
	notoserif: "NotoSerifMyanmar-Regular.ttf",
	padauk: "Padauk-Regular.ttf",
};

function fontFace(font: string): string {
	if (font === "mmtext") {
		return `@font-face{font-family:F;src:local("Myanmar Text")}`;
	}
	const file = fontFile[font];
	if (!file) throw new Error(`unknown font ${font}`);
	const b64 = readFileSync(join(FONT_DIR, file)).toString("base64");
	return `@font-face{font-family:F;src:url(data:font/ttf;base64,${b64})}`;
}

const esc = (s: string) =>
	s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

// Fractal noise as a tiled SVG, used to imitate paper grain and photo noise.
const NOISE_SVG = `url("data:image/svg+xml;utf8,${encodeURIComponent(
	'<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><filter id="n"><feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves="3" stitchTiles="stitch"/><feColorMatrix type="saturate" values="0"/></filter><rect width="100%" height="100%" filter="url(#n)"/></svg>',
)}")`;

function body(spec: PageSpec, lines: string[]): string {
	const [first = "", ...rest] = lines;
	switch (spec.template) {
		case "doc":
			return `<div class="doc"><h1>${esc(first)}</h1>${rest
				.map((l) => `<p>${esc(l)}</p>`)
				.join("")}</div>`;
		case "chat": {
			const bubbles: string[] = [];
			for (let i = 0; i < lines.length; i += 2) {
				const side = (i / 2) % 2 === 0 ? "in" : "out";
				bubbles.push(
					`<div class="b ${side}"><div>${esc(lines[i] ?? "")}</div><small>${esc(lines[i + 1] ?? "")}</small></div>`,
				);
			}
			return `<div class="phone chat">${bubbles.join("")}</div>`;
		}
		case "settings":
			return `<div class="phone settings"><h2>${esc(first)}</h2><div class="row"><span>${esc(rest[0] ?? "")}</span><span class="val">${esc(rest[1] ?? "")}</span></div>${rest
				.slice(2)
				.map((l) => `<div class="row">${esc(l)}</div>`)
				.join("")}</div>`;
		case "post":
			return `<div class="phone post"><div class="card"><div class="who"><b>${esc(first)}</b><small>${esc(rest[0] ?? "")}</small></div><p>${esc(rest[1] ?? "")}</p><div class="acts">${rest
				.slice(2)
				.map((l) => `<span>${esc(l)}</span>`)
				.join("")}</div></div></div>`;
		case "dialog":
			return `<div class="phone dim"><div class="dlg"><h3>${esc(first)}</h3><p>${esc(rest[0] ?? "")}</p><div class="btns"><span>${esc(rest[1] ?? "")}</span><span class="pri">${esc(rest[2] ?? "")}</span></div></div></div>`;
		case "form":
			return `<div class="doc form"><h1>${esc(first)}</h1>${rest
				.map((l) => `<p>${esc(l)}</p>`)
				.join("")}</div>`;
		case "table": {
			const rows: string[] = [];
			for (let i = 0; i < rest.length; i += 2) {
				const tag = i === 0 ? "th" : "td";
				rows.push(
					`<tr><${tag}>${esc(rest[i] ?? "")}</${tag}><${tag}>${esc(rest[i + 1] ?? "")}</${tag}></tr>`,
				);
			}
			return `<div class="doc"><h1>${esc(first)}</h1><table>${rows.join("")}</table></div>`;
		}
		case "sign":
			return `<div class="sign">${lines.map((l, i) => `<div class="${i === 0 ? "big" : "small"}">${esc(l)}</div>`).join("")}</div>`;
		default:
			throw new Error(`unknown template ${spec.template}`);
	}
}

function css(spec: PageSpec): string {
	const d = spec.degrade ?? {};
	const [bg = "#c62828", fg = "#fff"] = spec.colors ?? [];
	const filter = [
		d.blur ? `blur(${d.blur}px)` : "",
		d.contrast ? `contrast(${d.contrast})` : "",
		d.sepia ? `sepia(${d.sepia})` : "",
	].join(" ");
	const transform = [
		d.rotate ? `rotate(${d.rotate}deg)` : "",
		d.skew ? `perspective(900px) rotateY(${d.skew}deg) rotateX(4deg)` : "",
	].join(" ");
	const dark = spec.dark;
	return `
${fontFace(spec.font)}
*{box-sizing:border-box}
body{margin:0;background:${d.sepia ? "#efe4c8" : "#fff"};font-family:F,sans-serif;font-size:${spec.size}px;line-height:1.9;color:#111}
#page{position:relative;display:inline-block;padding:${spec.template === "sign" ? 60 : 0}px;background:${spec.template === "sign" ? "#8d8f87" : "inherit"}}
#content{filter:${filter || "none"};transform:${transform || "none"}}
#noise{position:absolute;inset:0;background:${NOISE_SVG};opacity:${d.noise ?? 0};mix-blend-mode:multiply;pointer-events:none}
.doc{width:1100px;padding:70px 90px;text-align:${spec.align ?? "left"}}
.doc h1{font-size:1.35em;margin:0 0 .6em}
.doc p{margin:0 0 .7em}
.form p{border-bottom:1px solid #999;padding-bottom:.2em}
table{border-collapse:collapse;min-width:620px}
th,td{border:1px solid #444;padding:.25em .9em;text-align:left}
th{background:#eee}
.phone{width:420px;min-height:200px;padding:18px 14px;background:${dark ? "#121212" : "#f2f2f7"};color:${dark ? "#eee" : "#111"}}
.b{max-width:78%;margin:8px 0;padding:8px 12px;border-radius:16px}
.b small{display:block;font-family:Segoe UI,sans-serif;font-size:11px;opacity:.6}
.b.in{background:#fff}
.b.out{background:#0b84ff;color:#fff;margin-left:auto}
.settings h2{font-size:1.5em;margin:4px 6px 12px}
.row{display:flex;justify-content:space-between;padding:12px 8px;border-bottom:1px solid #333}
.val{color:#8ab4f8}
.card{background:#fff;border-radius:10px;padding:14px}
.who small{display:block;color:#666}
.acts{display:flex;justify-content:space-around;border-top:1px solid #ddd;padding-top:8px;font-family:Segoe UI,sans-serif;color:#555}
.dim{background:#555;padding:60px 24px}
.dlg{background:#fff;border-radius:14px;padding:18px}
.dlg h3{margin:0 0 6px}
.btns{display:flex;justify-content:flex-end;gap:24px;color:#0b6bcb;font-weight:bold}
.sign{background:${bg};color:${fg};padding:30px 50px;border:8px solid ${fg};border-radius:12px;text-align:center;box-shadow:0 10px 30px rgba(0,0,0,.4)}
.sign .big{font-weight:bold;line-height:1.6}
.sign .small{font-size:.5em;font-family:Segoe UI,F,sans-serif}
`;
}

function html(spec: PageSpec, lines: string[]): string {
	return `<!doctype html><html lang="my"><head><meta charset="utf-8"><style>${css(spec)}</style></head><body><div id="page"><div id="content">${body(spec, lines)}</div><div id="noise"></div></div></body></html>`;
}

async function main() {
	const prefix = process.argv[2] ?? "";
	mkdirSync(OUT_DIR, { recursive: true });
	const browser = await puppeteer.launch({
		executablePath: CHROME,
		headless: true,
		args: ["--disable-gpu", "--hide-scrollbars"],
	});
	try {
		const page = await browser.newPage();
		await page.setViewport({ width: 1400, height: 1000 });
		for (const spec of loadManifest().pages) {
			if (spec.source !== "synthetic" || !spec.id.startsWith(prefix)) continue;
			const lines = readGt(spec.id).split("\n");
			const doc = html(spec, lines);
			writeFileSync(join(OUT_DIR, `${spec.id}.html`), doc);
			await page.setContent(doc, { waitUntil: "load" });
			await page.evaluate(() => document.fonts.ready);
			const el = await page.$("#page");
			if (!el) throw new Error("no #page");
			const scale = spec.degrade?.scale ?? 1;
			const box = await el.boundingBox();
			if (!box) throw new Error("no box");
			await page.setViewport({
				width: Math.ceil(box.width) + 20,
				height: Math.ceil(box.height) + 20,
				deviceScaleFactor: scale,
			});
			await el.screenshot({ path: join(OUT_DIR, `${spec.id}.png`) });
			console.log(
				`rendered ${spec.id} ${Math.round(box.width * scale)}x${Math.round(box.height * scale)}`,
			);
		}
	} finally {
		await browser.close();
	}
}

await main();
