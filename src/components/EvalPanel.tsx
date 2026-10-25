import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import type { Notify } from "../App";
import {
	type EvalReport,
	type ModelInfo,
	type PageScore,
	type ProviderId,
	type ProviderStatus,
	api,
	errorText,
	onAppEvent,
} from "../lib/api";
import { useT } from "../lib/i18n";

const pct = (x: number | null) =>
	x === null ? "fail" : `${(100 * x).toFixed(2)}%`;

/** Dev tools (SPEC §11): grapheme CER of a provider configuration on a test set. */
export function EvalPanel({
	providers,
	notify,
	onClose,
}: {
	providers: ProviderStatus[] | null;
	notify: Notify;
	onClose: () => void;
}) {
	const t = useT();
	const found = providers?.filter((p) => p.found) ?? [];
	const [folder, setFolder] = useState("");
	const [provider, setProvider] = useState<ProviderId | "">(found[0]?.id ?? "");
	const [models, setModels] = useState<ModelInfo[]>([]);
	const [model, setModel] = useState<string>("");
	const [prep, setPrep] = useState<"enhance" | "none">("enhance");
	const [progress, setProgress] = useState<{
		done: number;
		total: number;
	} | null>(null);
	const [live, setLive] = useState<PageScore[]>([]);
	const [report, setReport] = useState<EvalReport | null>(null);
	const [past, setPast] = useState<EvalReport[]>([]);

	useEffect(() => {
		api
			.evalReports()
			.then(setPast)
			.catch(() => {});
	}, []);

	useEffect(() => {
		if (!provider) return;
		api
			.listModels(provider)
			.then((m) => {
				setModels(m);
				setModel(m.find((x) => x.default)?.id ?? m[0]?.id ?? "");
			})
			.catch((e) => notify(errorText(e), true));
	}, [provider, notify]);

	useEffect(() => {
		const un = onAppEvent((e) => {
			if (e.kind === "eval_progress") {
				setProgress({ done: e.done, total: e.total });
				setLive((l) => [...l, e.page]);
			} else if (e.kind === "eval_done") {
				setProgress(null);
				setReport(e.report);
				setPast((p) => [e.report, ...p]);
			}
		});
		return () => {
			un.then((f) => f());
		};
	}, []);

	const start = async () => {
		if (!folder || !provider) return;
		try {
			setLive([]);
			setReport(null);
			const total = await api.evalStart(folder, provider, model || null, prep);
			setProgress({ done: 0, total });
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const copy = async (r: EvalReport) => {
		await navigator.clipboard.writeText(await api.evalMarkdown(r));
		notify(t("ws.copied"));
	};

	const shown = report ?? (live.length ? null : null);

	return (
		// biome-ignore lint/a11y/useKeyWithClickEvents: Escape is handled on the dialog; this is the backdrop
		<div className="overlay" onClick={onClose}>
			<dialog
				open
				className="dialog wide"
				aria-label={t("ev.title")}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.key === "Escape" && onClose()}
			>
				<h2>{t("ev.title")}</h2>
				<p className="small muted">{t("ev.hint")}</p>
				<div className="row">
					<code className="grow small" style={{ overflowWrap: "anywhere" }}>
						{folder || "—"}
					</code>
					<button
						type="button"
						onClick={async () => {
							const d = await open({ directory: true });
							if (typeof d === "string") setFolder(d);
						}}
					>
						{t("ev.choose")}
					</button>
				</div>
				<div className="row" style={{ marginTop: 8 }}>
					<select
						value={provider}
						onChange={(e) => setProvider(e.target.value as ProviderId)}
						aria-label={t("run.provider")}
					>
						{found.map((p) => (
							<option key={p.id} value={p.id}>
								{p.id}
							</option>
						))}
					</select>
					<select
						value={model}
						onChange={(e) => setModel(e.target.value)}
						aria-label={t("run.model")}
					>
						{models.map((m) => (
							<option key={m.id} value={m.id}>
								{m.label}
							</option>
						))}
					</select>
					<label className="row">
						{t("ev.prep")}
						<select
							value={prep}
							onChange={(e) => setPrep(e.target.value as "enhance" | "none")}
						>
							<option value="enhance">{t("prep.enhance")}</option>
							<option value="none">{t("prep.none")}</option>
						</select>
					</label>
					<div className="grow" />
					{progress ? (
						<button type="button" onClick={() => api.evalCancel()}>
							{t("ev.cancel")}
						</button>
					) : (
						<button
							type="button"
							className="primary"
							disabled={!folder || !provider}
							onClick={start}
						>
							{t("ev.run")}
						</button>
					)}
				</div>

				{progress && (
					<div style={{ marginTop: 8 }}>
						<div className="small">
							{t("ev.progress", { done: progress.done, total: progress.total })}
						</div>
						<div className="progress">
							<div
								style={{
									width: `${progress.total ? (100 * progress.done) / progress.total : 0}%`,
								}}
							/>
						</div>
					</div>
				)}

				{(shown || live.length > 0) && (
					<div style={{ marginTop: 10 }}>
						{shown && (
							<div className="row">
								<strong>
									{t("ev.overall", {
										cer: pct(shown.overall),
										raw: pct(shown.overall_raw),
									})}
									{shown.cancelled ? ` · ${t("ev.cancelled")}` : ""}
								</strong>
								<div className="grow" />
								<button type="button" onClick={() => copy(shown)}>
									{t("ev.copy")}
								</button>
							</div>
						)}
						{shown && (
							<div className="small muted">
								{Object.entries(shown.by_category)
									.map(([c, v]) => `${c} ${pct(v)}`)
									.join(" · ")}
							</div>
						)}
						<table className="glossary" style={{ marginTop: 6 }}>
							<tbody>
								{(shown?.pages ?? live).map((p) => (
									<tr key={p.id}>
										<td>{p.id}</td>
										<td className="muted">{p.mode}</td>
										<td>{pct(p.cer)}</td>
										<td className="muted">{pct(p.cer_raw)}</td>
										<td className="muted">{p.seconds.toFixed(0)}s</td>
										<td className="error">{p.error ?? ""}</td>
									</tr>
								))}
							</tbody>
						</table>
					</div>
				)}

				<h3 style={{ marginTop: 14, fontSize: 14 }}>{t("ev.past")}</h3>
				{!past.length && <p className="small muted">{t("ev.none")}</p>}
				{past.slice(0, 10).map((r) => (
					<div
						key={r.started_at}
						className="row small"
						style={{ padding: "3px 0" }}
					>
						<span className="grow">
							{new Date(r.started_at).toLocaleString()} · {r.config.provider}{" "}
							{r.config.model ?? ""} · {r.config.prep} · {r.pages.length} pages
						</span>
						<strong>{pct(r.overall)}</strong>
						<button type="button" onClick={() => setReport(r)}>
							{t("common.open")}
						</button>
					</div>
				))}

				<div className="row" style={{ marginTop: 12 }}>
					<div className="grow" />
					<button type="button" onClick={onClose}>
						{t("common.close")}
					</button>
				</div>
			</dialog>
		</div>
	);
}
