import { save } from "@tauri-apps/plugin-dialog";
import { type ReactNode, useState } from "react";
import type { Notify, Settings } from "../App";
import { DOCX_FONTS, DPIS, api, errorText } from "../lib/api";
import { useT } from "../lib/i18n";

function Modal({
	title,
	onClose,
	children,
}: { title: string; onClose: () => void; children: ReactNode }) {
	return (
		// biome-ignore lint/a11y/useKeyWithClickEvents: Escape is handled on the dialog; this is the backdrop
		<div className="overlay" onClick={onClose}>
			<dialog
				open
				className="dialog"
				aria-label={title}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.key === "Escape" && onClose()}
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

type Format = "txt" | "txt_zawgyi" | "docx";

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

	const run = async () => {
		const ext = format === "docx" ? "docx" : "txt";
		const suffix = format === "txt_zawgyi" ? " (Zawgyi)" : "";
		const path = await save({
			defaultPath: `${name}${suffix}.${ext}`,
			filters: [{ name: ext === "docx" ? "Word" : "Text", extensions: [ext] }],
		});
		if (!path) return;
		try {
			if (format === "docx") {
				setSetting("export.font", font);
				await api.exportDocx(projectId, path, pageBreaks, font);
			} else {
				await api.exportTxt(
					projectId,
					path,
					pageBreaks,
					format === "txt_zawgyi",
				);
			}
			notify(t("ws.exported", { path }));
			onClose();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	return (
		<Modal title={t("export.menu")} onClose={onClose}>
			{(["txt", "txt_zawgyi", "docx"] as Format[]).map((f) => (
				<label key={f} className="row" style={{ padding: "3px 0" }}>
					<input
						type="radio"
						name="format"
						checked={format === f}
						onChange={() => setFormat(f)}
					/>
					{t(
						f === "txt"
							? "export.txt"
							: f === "txt_zawgyi"
								? "export.txtZawgyi"
								: "export.docx",
					)}
				</label>
			))}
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
					{t("export.save")}
				</button>
			</div>
		</Modal>
	);
}
