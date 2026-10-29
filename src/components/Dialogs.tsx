import { save } from "@tauri-apps/plugin-dialog";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type Content,
	DOCX_FONTS,
	DPIS,
	type Direction,
	type GlossaryEntry,
	api,
	errorText,
	onAppEvent,
} from "../lib/api";
import { useT } from "../lib/i18n";

export function Modal({
	title,
	onClose,
	busy = false,
	wide = false,
	children,
}: {
	title: string;
	onClose: () => void;
	/** Work is running: busy cursor, and the dialog cannot be dismissed. */
	busy?: boolean;
	/** Use most of the window (review grids). */
	wide?: boolean;
	children: ReactNode;
}) {
	const close = busy ? () => {} : onClose;
	return (
		// biome-ignore lint/a11y/useKeyWithClickEvents: Escape is handled on the dialog; this is the backdrop
		<div className={busy ? "overlay busy" : "overlay"} onClick={close}>
			<dialog
				open
				className={wide ? "dialog wide" : "dialog"}
				aria-label={title}
				aria-busy={busy}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => {
					if (e.key !== "Escape") return;
					// A dialog opened from a dialog closes alone.
					e.stopPropagation();
					close();
				}}
			>
				<h2>{title}</h2>
				{children}
			</dialog>
		</div>
	);
}

/** Choose the DPI for a PDF, then import it. */
export function PdfDialog({
	path,
	settings,
	setSetting,
	onImport,
	onClose,
}: {
	path: string;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	onImport: (dpi: number) => void;
	onClose: () => void;
}) {
	const t = useT();
	const [dpi, setDpi] = useState(Number(settings["import.dpi"]) || 200);
	return (
		<Modal title={t("pdf.title")} onClose={onClose}>
			<p className="small" style={{ overflowWrap: "anywhere" }}>
				{path}
			</p>
			<label className="row">
				{t("pdf.dpi")}
				<select value={dpi} onChange={(e) => setDpi(Number(e.target.value))}>
					{DPIS.map((d) => (
						<option key={d} value={d}>
							{d} DPI
						</option>
					))}
				</select>
			</label>
			<p className="small muted">{t("pdf.dpiHint")}</p>
			<div className="row" style={{ marginTop: 12 }}>
				<div className="grow" />
				<button type="button" onClick={onClose}>
					{t("common.cancel")}
				</button>
				<button
					type="button"
					className="primary"
					onClick={() => {
						setSetting("import.dpi", String(dpi));
						onImport(dpi);
					}}
				>
					{t("pdf.import")}
				</button>
			</div>
		</Modal>
	);
}

type Format = "txt" | "txt_zawgyi" | "docx" | "pdf" | "epub";

export function ExportDialog({
	projectId,
	name,
	pageBreaks,
	settings,
	setSetting,
	notify,
	onClose,
}: {
	projectId: number;
	name: string;
	pageBreaks: boolean;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	notify: Notify;
	onClose: () => void;
}) {
	const t = useT();
	const [format, setFormat] = useState<Format>("txt");
	const [font, setFont] = useState(settings["export.font"] || DOCX_FONTS[0]);
	const [content, setContent] = useState<Content>(
		(settings["export.content"] as Content) || "transcript",
	);
	const [clean, setClean] = useState(settings["export.clean"] === "1");
	const direction = (settings["translate.direction"] as Direction) || "my-en";
	const [busy, setBusy] = useState(false);
	const [pagesDone, setPagesDone] = useState<{
		done: number;
		total: number;
	} | null>(null);

	useEffect(() => {
		if (!busy) return;
		const un = onAppEvent((e) => {
			if (e.kind === "export_progress" && e.project_id === projectId)
				setPagesDone({ done: e.done, total: e.total });
		});
		return () => {
			un.then((f) => f());
		};
	}, [busy, projectId]);

	const run = async () => {
		const ext =
			format === "docx" || format === "pdf" || format === "epub"
				? format
				: "txt";
		const suffix =
			(format === "txt_zawgyi" ? " (Zawgyi)" : "") +
			(content === "transcript"
				? ""
				: ` (${content === "both" ? direction : direction.split("-")[1]})`);
		const path = await save({
			defaultPath: `${name}${suffix}.${ext}`,
			filters: [
				{
					name: { docx: "Word", pdf: "PDF", epub: "EPUB", txt: "Text" }[ext],
					extensions: [ext],
				},
			],
		});
		if (!path) return;
		setPagesDone(null);
		setBusy(true);
		try {
			setSetting("export.content", content);
			if (format === "pdf" || format === "epub") {
				setSetting("export.clean", clean ? "1" : "0");
				await (format === "pdf" ? api.exportPdf : api.exportEpub)(
					projectId,
					path,
					clean,
				);
			} else if (format === "docx") {
				setSetting("export.font", font);
				await api.exportDocx(
					projectId,
					path,
					pageBreaks,
					font,
					content,
					direction,
				);
			} else {
				await api.exportTxt(
					projectId,
					path,
					pageBreaks,
					format === "txt_zawgyi",
					content,
					direction,
				);
			}
			notify(t("ws.exported", { path }));
			onClose();
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			setBusy(false);
		}
	};

	return (
		<Modal title={t("export.menu")} onClose={onClose} busy={busy}>
			<fieldset className="plain" disabled={busy}>
				<label className="row" style={{ marginBottom: 8 }}>
					{t("export.content")}
					<select
						value={content}
						onChange={(e) => setContent(e.target.value as Content)}
					>
						<option value="transcript">{t("export.transcript")}</option>
						<option value="translation">
							{t("export.translation")} (
							{direction === "my-en" ? t("tr.myEn") : t("tr.enMy")})
						</option>
						<option value="both">{t("export.both")}</option>
					</select>
				</label>
				{(["txt", "txt_zawgyi", "docx", "pdf", "epub"] as Format[]).map((f) => (
					<label key={f} className="row" style={{ padding: "3px 0" }}>
						<input
							type="radio"
							name="format"
							checked={format === f}
							onChange={() => setFormat(f)}
						/>
						{t(
							(
								{
									txt: "export.txt",
									txt_zawgyi: "export.txtZawgyi",
									docx: "export.docx",
									pdf: "export.pdf",
									epub: "export.epub",
								} as const
							)[f],
						)}
					</label>
				))}
				{format === "pdf" && (
					<p className="small muted">{t("export.pdfHint")}</p>
				)}
				{format === "epub" && (
					<p className="small muted">{t("export.epubHint")}</p>
				)}
				{(format === "pdf" || format === "epub") && (
					<div style={{ marginTop: 8 }}>
						<label className="row">
							{t("export.images")}
							<select
								value={clean ? "clean" : "scanned"}
								onChange={(e) => setClean(e.target.value === "clean")}
							>
								<option value="scanned">{t("export.asScanned")}</option>
								<option value="clean">{t("export.cleaned")}</option>
							</select>
						</label>
						{clean && <p className="small muted">{t("export.cleanHint")}</p>}
					</div>
				)}
				{format === "docx" && (
					<div style={{ marginTop: 8 }}>
						<label className="row">
							{t("export.font")}
							<select value={font} onChange={(e) => setFont(e.target.value)}>
								{DOCX_FONTS.map((f) => (
									<option key={f} value={f}>
										{f}
									</option>
								))}
							</select>
						</label>
						<p className="small muted">{t("export.fontHint")}</p>
					</div>
				)}
				<div className="row" style={{ marginTop: 12 }}>
					<span className="small muted">
						{pageBreaks ? `✓ ${t("ws.pageBreaks")}` : ""}
					</span>
					<div className="grow" />
					<button type="button" onClick={onClose}>
						{t("common.cancel")}
					</button>
					<button type="button" className="primary" onClick={run}>
						{busy ? (
							<>
								<span className="spinner" aria-hidden="true" />
								{pagesDone
									? t("export.progress", {
											done: pagesDone.done,
											total: pagesDone.total,
										})
									: t("export.saving")}
							</>
						) : (
							t("export.save")
						)}
					</button>
				</div>
			</fieldset>
		</Modal>
	);
}

/** The project glossary: sent with every translation and analysis request. */
export function GlossaryDialog({
	projectId,
	notify,
	onClose,
}: { projectId: number; notify: Notify; onClose: () => void }) {
	const t = useT();
	const [items, setItems] = useState<GlossaryEntry[]>([]);
	const [draft, setDraft] = useState({ term: "", translation: "", note: "" });

	const load = useCallback(() => {
		api
			.glossary(projectId)
			.then(setItems)
			.catch((e) => notify(errorText(e), true));
	}, [projectId, notify]);
	useEffect(load, []);

	const add = async () => {
		if (!draft.term.trim()) return;
		try {
			await api.glossaryUpsert(
				projectId,
				draft.term,
				draft.translation,
				draft.note,
			);
			setDraft({ term: "", translation: "", note: "" });
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const update = async (g: GlossaryEntry) => {
		try {
			await api.glossaryUpdate(g.id, g.term, g.translation, g.note);
		} catch (e) {
			notify(errorText(e), true);
			load();
		}
	};

	const set = (id: number, patch: Partial<GlossaryEntry>) =>
		setItems((xs) => xs.map((x) => (x.id === id ? { ...x, ...patch } : x)));

	return (
		<Modal title={t("gl.title")} onClose={onClose}>
			{!items.length && <p className="small muted">{t("gl.empty")}</p>}
			<table className="glossary">
				<thead>
					<tr>
						<th>{t("gl.term")}</th>
						<th>{t("gl.translation")}</th>
						<th>{t("gl.note")}</th>
						<th />
					</tr>
				</thead>
				<tbody>
					{items.map((g) => (
						<tr key={g.id}>
							{(["term", "translation", "note"] as const).map((f) => (
								<td key={f}>
									<input
										type="text"
										lang={f === "term" ? "my" : undefined}
										value={g[f]}
										onChange={(e) => set(g.id, { [f]: e.target.value })}
										onBlur={() => update(g)}
									/>
								</td>
							))}
							<td>
								<button
									type="button"
									className="ghost danger"
									aria-label={t("common.delete")}
									onClick={() => api.glossaryDelete(g.id).then(load)}
								>
									✕
								</button>
							</td>
						</tr>
					))}
					<tr>
						{(["term", "translation", "note"] as const).map((f) => (
							<td key={f}>
								<input
									type="text"
									lang={f === "term" ? "my" : undefined}
									placeholder={t(`gl.${f}` as "gl.term")}
									value={draft[f]}
									onChange={(e) =>
										setDraft((d) => ({ ...d, [f]: e.target.value }))
									}
									onKeyDown={(e) => e.key === "Enter" && add()}
								/>
							</td>
						))}
						<td>
							<button
								type="button"
								className="primary"
								disabled={!draft.term.trim()}
								onClick={add}
							>
								{t("gl.add")}
							</button>
						</td>
					</tr>
				</tbody>
			</table>
			<div className="row" style={{ marginTop: 12 }}>
				<div className="grow" />
				<button type="button" onClick={onClose}>
					{t("common.close")}
				</button>
			</div>
		</Modal>
	);
}
