import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type Block,
	type Citation,
	type Page,
	type PrepSettings,
	type ProviderId,
	type ProviderStatus,
	type Run,
	api,
	errorText,
	onAppEvent,
} from "../lib/api";
import { usePageImage } from "../lib/hooks";
import { useT } from "../lib/i18n";
import { toBase64 } from "../lib/text";
import { AnalysisPanel } from "./AnalysisPanel";
import { ExportDialog, GlossaryDialog, PdfDialog } from "./Dialogs";
import { ImagePane } from "./ImagePane";
import { RunBar } from "./RunBar";
import { SplitDialog } from "./SplitDialog";
import { TextPane } from "./TextPane";

const IMAGE_EXTS = ["png", "jpg", "jpeg", "webp", "tif", "tiff", "gif", "bmp"];

function Thumb({
	page,
	active,
	selected,
	onClick,
}: {
	page: Page;
	active: boolean;
	selected: boolean;
	onClick: (e: React.MouseEvent) => void;
}) {
	const t = useT();
	const url = usePageImage(page.id, "thumb");
	const status = t(`status.${page.status}`);
	return (
		<button
			type="button"
			className={`thumb ${active ? "active" : ""} ${selected ? "selected" : ""}`}
			onClick={onClick}
			title={`${page.source_name} · ${status}${page.edited ? ` · ${t("status.edited")}` : ""}`}
			aria-pressed={selected}
		>
			{url ? <img src={url} alt="" /> : <img alt="" />}
			<div className="label">
				<span className={`dot ${page.status}`} aria-label={status} />
				<span>
					{page.ordinal}. {page.source_name}
				</span>
			</div>
		</button>
	);
}

export function Workspace({
	projectId,
	name,
	providers,
	settings,
	setSetting,
	notify,
	onBack,
	onShowProviders,
}: {
	projectId: number;
	name: string;
	providers: ProviderStatus[] | null;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	notify: Notify;
	onBack: () => void;
	onShowProviders: () => void;
}) {
	const t = useT();
	const [pages, setPages] = useState<Page[]>([]);
	const [activeId, setActiveId] = useState<number | null>(null);
	const [selected, setSelected] = useState<Set<number>>(new Set());
	const [runs, setRuns] = useState<Run[]>([]);
	const [importErrors, setImportErrors] = useState<
		{ name: string; error: string }[]
	>([]);
	const [pageBreaks, setPageBreaks] = useState(false);
	const [activeBlock, setActiveBlock] = useState<Block | null>(null);
	const [confirmDelete, setConfirmDelete] = useState(false);
	const [versionTick, setVersionTick] = useState(0);
	const lastClicked = useRef<number | null>(null);
	const [pdfQueue, setPdfQueue] = useState<string[]>([]);
	const [progress, setProgress] = useState<{
		done: number;
		total: number;
	} | null>(null);
	const [showExport, setShowExport] = useState(false);
	const [showGlossary, setShowGlossary] = useState(false);
	const [showAnalysis, setShowAnalysis] = useState(false);
	const [showSplit, setShowSplit] = useState(false);
	const [straightening, setStraightening] = useState<{
		done: number;
		total: number;
	} | null>(null);
	const [jump, setJump] = useState<{ blockId: string; n: number } | null>(null);
	const onJump = (c: Citation) => {
		setActiveId(c.page_id);
		setJump({ blockId: c.block_id, n: Date.now() });
	};
	const [choice, setChoice] = useState<{
		provider: ProviderId;
		model: string | null;
	} | null>(null);

	const loadPages = useCallback(async () => {
		try {
			const ps = await api.listPages(projectId);
			setPages(ps);
			setActiveId((cur) =>
				cur !== null && ps.some((p) => p.id === cur)
					? cur
					: (ps[0]?.id ?? null),
			);
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [projectId, notify]);

	useEffect(() => {
		loadPages();
		api
			.recentRuns()
			.then(setRuns)
			.catch(() => {});
	}, [loadPages]);

	// Live updates from the job queue.
	const pageIds = useMemo(() => new Set(pages.map((p) => p.id)), [pages]);
	const activeRef = useRef(activeId);
	activeRef.current = activeId;
	useEffect(() => {
		const un = onAppEvent((e) => {
			if (e.kind === "run_updated") {
				setRuns((rs) =>
					[e.run, ...rs.filter((r) => r.id !== e.run.id)].sort(
						(a, b) => b.id - a.id,
					),
				);
				if (e.run.status === "failed" && e.run.error) notify(e.run.error, true);
			} else if (e.kind === "import_progress") {
				if (e.project_id === projectId)
					setProgress(
						e.done < e.total ? { done: e.done, total: e.total } : null,
					);
			} else if (e.kind === "page_updated") {
				loadPages();
				if (e.page_id === activeRef.current) setVersionTick((n) => n + 1);
			}
		});
		return () => {
			un.then((f) => f());
		};
	}, [loadPages, notify, projectId]);

	const active = pages.find((p) => p.id === activeId) ?? null;

	const clickThumb = (page: Page, e: React.MouseEvent) => {
		if (e.shiftKey && lastClicked.current !== null) {
			const a = pages.findIndex((p) => p.id === lastClicked.current);
			const b = pages.findIndex((p) => p.id === page.id);
			const [lo, hi] = a < b ? [a, b] : [b, a];
			setSelected(new Set(pages.slice(lo, hi + 1).map((p) => p.id)));
		} else if (e.ctrlKey || e.metaKey) {
			setSelected((s) => {
				const n = new Set(s);
				n.has(page.id) ? n.delete(page.id) : n.add(page.id);
				return n;
			});
		} else {
			setSelected(new Set());
		}
		lastClicked.current = page.id;
		setActiveId(page.id);
		setActiveBlock(null);
		setConfirmDelete(false);
	};

	const importFiles = async () => {
		const picked = await open({
			multiple: true,
			filters: [{ name: "Images, PDF", extensions: [...IMAGE_EXTS, "pdf"] }],
		});
		if (!picked) return;
		const all = Array.isArray(picked) ? picked : [picked];
		const isPdf = (p: string) => p.toLowerCase().endsWith(".pdf");
		const images = all.filter((p) => !isPdf(p));
		// PDFs go through the DPI dialog, one at a time.
		setPdfQueue(all.filter(isPdf));
		if (!images.length) return;
		try {
			const r = await api.importFiles(projectId, images);
			setImportErrors(r.errors);
			await loadPages();
			if (r.added[0] !== undefined) setActiveId(r.added[0]);
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const importPdf = async (path: string, dpi: number) => {
		setPdfQueue((q) => q.slice(1));
		setProgress({ done: 0, total: 0 });
		try {
			const r = await api.importPdf(projectId, path, dpi);
			setImportErrors(r.errors);
			await loadPages();
			if (r.added[0] !== undefined) setActiveId(r.added[0]);
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			setProgress(null);
		}
	};

	// Paste an image from the clipboard (screenshots).
	useEffect(() => {
		const onPaste = async (e: ClipboardEvent) => {
			const target = e.target as HTMLElement | null;
			if (target?.closest("textarea, input")) return;
			const item = [...(e.clipboardData?.items ?? [])].find((i) =>
				i.type.startsWith("image/"),
			);
			const file = item?.getAsFile();
			if (!file) return;
			e.preventDefault();
			try {
				const stamp = new Date().toISOString().slice(0, 19).replace("T", " ");
				const id = await api.importImageData(
					projectId,
					`Pasted ${stamp}.png`,
					toBase64(await file.arrayBuffer()),
				);
				await loadPages();
				setActiveId(id);
			} catch (err) {
				notify(errorText(err), true);
			}
		};
		window.addEventListener("paste", onPaste);
		return () => window.removeEventListener("paste", onPaste);
	}, [projectId, loadPages, notify]);

	const copyAll = async () => {
		try {
			await navigator.clipboard.writeText(
				await api.projectText(projectId, pageBreaks),
			);
			notify(t("ws.copied"));
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const copyAllZawgyi = async () => {
		try {
			const text = await api.projectText(projectId, pageBreaks);
			await navigator.clipboard.writeText(await api.toZawgyi(text));
			notify(t("ws.copied"));
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const deletePage = async () => {
		if (!active) return;
		try {
			await api.deletePage(active.id);
			setConfirmDelete(false);
			setSelected((s) => {
				const n = new Set(s);
				n.delete(active.id);
				return n;
			});
			await loadPages();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const setPrep = async (prep: PrepSettings, toSelected: boolean) => {
		if (!active) return;
		const ids = toSelected && selected.size > 0 ? [...selected] : [active.id];
		try {
			if (ids.length === 1) {
				await api.setPrep(ids, prep);
			} else {
				// Each page keeps its own straightening: tilts differ page to page.
				for (const id of ids) {
					const own = pages.find((p) => p.id === id)?.prep.deskew ?? 0;
					await api.setPrep([id], { ...prep, deskew: own });
				}
			}
			await loadPages();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const straighten = async () => {
		setStraightening({ done: 0, total: pages.length });
		const un = onAppEvent((e) => {
			if (e.kind === "straighten_progress" && e.project_id === projectId)
				setStraightening({ done: e.done, total: e.total });
		});
		try {
			const r = await api.straightenPages(projectId);
			notify(
				t("ws.straightened", {
					turned: r.turned,
					checked: r.checked,
					deg: r.largest.toFixed(1),
					kept: r.kept,
					none: r.no_lines,
				}),
			);
			for (const err of r.errors) notify(err, true);
			await loadPages();
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			(await un)();
			setStraightening(null);
		}
	};

	const projectRuns = runs.filter((r) => pageIds.has(r.page_id));

	return (
		<div className={`workspace ${showAnalysis ? "with-drawer" : ""}`}>
			<div className="ws-head">
				<button type="button" className="ghost" onClick={onBack}>
					← {t("ws.back")}
				</button>
				<h2 lang="my">{name}</h2>
				<button type="button" className="primary" onClick={importFiles}>
					{t("ws.import")}
				</button>
				<span className="small muted">{t("ws.pasteHint")}</span>
				<div className="grow" />
				<label className="small row">
					<input
						type="checkbox"
						checked={pageBreaks}
						onChange={(e) => setPageBreaks(e.target.checked)}
					/>
					{t("ws.pageBreaks")}
				</label>
				<button type="button" onClick={copyAll} disabled={!pages.length}>
					{t("ws.copyAll")}
				</button>
				<button
					type="button"
					onClick={() => setShowSplit(true)}
					disabled={!pages.length}
				>
					{t("split.menu")}…
				</button>
				<button
					type="button"
					title={t("ws.straightenHint")}
					onClick={straighten}
					disabled={!pages.length || straightening !== null}
				>
					{straightening
						? t("ws.straightening", straightening)
						: t("ws.straighten")}
				</button>
				<button type="button" onClick={() => setShowGlossary(true)}>
					{t("gl.title")}
				</button>
				<button
					type="button"
					className={showAnalysis ? "primary" : ""}
					onClick={() => setShowAnalysis((v) => !v)}
					disabled={!pages.length}
				>
					{t("an.title")}
				</button>
				<button type="button" onClick={copyAllZawgyi} disabled={!pages.length}>
					{t("export.copyZawgyi")}
				</button>
				<button
					type="button"
					onClick={() => setShowExport(true)}
					disabled={!pages.length}
				>
					{t("export.menu")}…
				</button>
			</div>

			{progress && (
				<div className="import-progress">
					{t("pdf.progress", {
						done: progress.done,
						total: progress.total || "…",
					})}
					<div className="progress">
						<div
							style={{
								width: `${progress.total ? (100 * progress.done) / progress.total : 3}%`,
							}}
						/>
					</div>
				</div>
			)}
			{pdfQueue[0] && (
				<PdfDialog
					path={pdfQueue[0]}
					settings={settings}
					setSetting={setSetting}
					onImport={(dpi) => importPdf(pdfQueue[0] as string, dpi)}
					onClose={() => setPdfQueue((q) => q.slice(1))}
				/>
			)}
			{showGlossary && (
				<GlossaryDialog
					projectId={projectId}
					notify={notify}
					onClose={() => setShowGlossary(false)}
				/>
			)}
			{showAnalysis && (
				<AnalysisPanel
					projectId={projectId}
					pages={pages}
					active={active}
					activeBlock={activeBlock}
					selected={selected}
					runs={projectRuns}
					choice={choice}
					notify={notify}
					onJump={onJump}
					onGlossaryChanged={() => {}}
					onClose={() => setShowAnalysis(false)}
				/>
			)}
			{showSplit && (
				<SplitDialog
					projectId={projectId}
					pages={pages}
					providers={providers}
					settings={settings}
					notify={notify}
					onChanged={loadPages}
					onClose={() => setShowSplit(false)}
				/>
			)}
			{showExport && (
				<ExportDialog
					projectId={projectId}
					name={name}
					pageBreaks={pageBreaks}
					settings={settings}
					setSetting={setSetting}
					notify={notify}
					onClose={() => setShowExport(false)}
				/>
			)}

			<nav className="strip" aria-label="Pages" title={t("ws.selectHint")}>
				{pages.map((p) => (
					<Thumb
						key={p.id}
						page={p}
						active={p.id === activeId}
						selected={selected.has(p.id)}
						onClick={(e) => clickThumb(p, e)}
					/>
				))}
				{!pages.length && <p className="small muted">{t("ws.noPages")}</p>}
			</nav>

			<section className="pane image-pane">
				{importErrors.length > 0 && (
					<div className="banner bad small" style={{ margin: 8 }}>
						{t("ws.importErrors", { n: importErrors.length })}
						<ul style={{ margin: "4px 0 6px" }}>
							{importErrors.map((e) => (
								<li key={e.name}>
									{e.name}: {e.error}
								</li>
							))}
						</ul>
						<button type="button" onClick={() => setImportErrors([])}>
							{t("common.close")}
						</button>
					</div>
				)}
				{active ? (
					<ImagePane
						key={active.id}
						page={active}
						activeBlock={activeBlock}
						selectedCount={selected.size}
						onPrep={setPrep}
						onDelete={() => setConfirmDelete(true)}
					/>
				) : (
					<p className="empty">{t("ws.noPages")}</p>
				)}
				{confirmDelete && active && (
					<div className="banner bad small" style={{ margin: 8 }}>
						<div lang="my">
							{t("common.confirmDelete", { name: active.source_name })}
						</div>
						<div className="row" style={{ marginTop: 6 }}>
							<button type="button" className="danger" onClick={deletePage}>
								{t("common.yesDelete")}
							</button>
							<button type="button" onClick={() => setConfirmDelete(false)}>
								{t("common.cancel")}
							</button>
						</div>
					</div>
				)}
			</section>

			<section className="pane text-pane">
				{active && (
					<TextPane
						key={active.id}
						page={active}
						runs={projectRuns}
						refreshKey={versionTick}
						notify={notify}
						onActiveBlock={setActiveBlock}
						choice={choice}
						settings={settings}
						setSetting={setSetting}
						pages={pages}
						jump={jump}
					/>
				)}
			</section>

			<RunBar
				pages={pages}
				active={active}
				selected={selected}
				runs={projectRuns}
				providers={providers}
				settings={settings}
				setSetting={setSetting}
				notify={notify}
				onShowProviders={onShowProviders}
				onChoice={setChoice}
			/>
		</div>
	);
}
