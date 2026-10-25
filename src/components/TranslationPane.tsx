import { useCallback, useEffect, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type Direction,
	type Page,
	type PaliHandling,
	type ProviderId,
	type Register,
	type Run,
	type TranslationView,
	type Version,
	api,
	errorText,
} from "../lib/api";
import { useT } from "../lib/i18n";
import { hasMyanmar } from "../lib/text";

/** Stage E: source and translation side by side, block by block. */
export function TranslationPane({
	page,
	pages,
	runs,
	refreshKey,
	choice,
	settings,
	setSetting,
	notify,
}: {
	page: Page;
	pages: Page[];
	runs: Run[];
	refreshKey: number;
	choice: { provider: ProviderId; model: string | null } | null;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	notify: Notify;
}) {
	const t = useT();
	const direction = (settings["translate.direction"] as Direction) || "my-en";
	const register = (settings["translate.register"] as Register) || "formal";
	const pali =
		(settings["translate.pali"] as PaliHandling) || "keep_with_gloss";
	const [source, setSource] = useState<Version | null>(null);
	const [view, setView] = useState<TranslationView | null | undefined>(
		undefined,
	);
	const [drafts, setDrafts] = useState<Record<string, string>>({});
	const [editing, setEditing] = useState<string | null>(null);

	const load = useCallback(async () => {
		try {
			const [s, v] = await Promise.all([
				api.currentVersion(page.id),
				api.translation(page.id, direction),
			]);
			setSource(s);
			setView(v);
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [page.id, direction, notify]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: refreshKey is the trigger
	useEffect(() => {
		load();
	}, [load, refreshKey]);

	const mine = runs.filter((r) => r.stage === "translate");
	const running = mine.some(
		(r) =>
			r.page_id === page.id &&
			(r.status === "queued" || r.status === "running"),
	);
	const lastDone = mine.find((r) => r.page_id === page.id && r.finished_at)?.id;
	// biome-ignore lint/correctness/useExhaustiveDependencies: lastDone is the trigger
	useEffect(() => {
		load();
	}, [lastDone]);

	const transcribed = pages.filter(
		(p) => p.status === "done" || p.status === "needs_review",
	);

	const run = async (ids: number[]) => {
		if (!choice || !ids.length) return;
		try {
			await api.translate(
				ids,
				choice.provider,
				choice.model,
				direction,
				register,
				pali,
			);
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const save = async () => {
		const edits = Object.entries(drafts).map(([id, text]) => ({ id, text }));
		if (!edits.length) return;
		try {
			await api.saveTranslation(page.id, direction, edits);
			setDrafts({});
			setEditing(null);
			notify(t("tr.saved"));
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const tr = view?.translation;
	const byId = new Map(tr?.blocks.map((b) => [b.id, b.text]) ?? []);
	const missing = new Set(tr?.missing ?? []);

	return (
		<div className="small">
			<div className="row" style={{ marginBottom: 6 }}>
				<label className="row">
					{t("tr.direction")}
					<select
						value={direction}
						onChange={(e) => setSetting("translate.direction", e.target.value)}
					>
						<option value="my-en">{t("tr.myEn")}</option>
						<option value="en-my">{t("tr.enMy")}</option>
					</select>
				</label>
				<label className="row">
					{t("tr.register")}
					<select
						value={register}
						onChange={(e) => setSetting("translate.register", e.target.value)}
					>
						<option value="formal">{t("tr.formal")}</option>
						<option value="literary">{t("tr.literary")}</option>
						<option value="plain">{t("tr.plain")}</option>
					</select>
				</label>
				<label className="row">
					{t("tr.pali")}
					<select
						value={pali}
						onChange={(e) => setSetting("translate.pali", e.target.value)}
					>
						<option value="keep_with_gloss">{t("tr.paliKeep")}</option>
						<option value="translate">{t("tr.paliTranslate")}</option>
					</select>
				</label>
			</div>
			<div className="row" style={{ marginBottom: 8 }}>
				<button
					type="button"
					className="primary"
					disabled={!choice || running || !source}
					onClick={() => run([page.id])}
				>
					{running ? t("tr.running") : t("tr.page")}
				</button>
				<button
					type="button"
					disabled={!choice || !transcribed.length}
					onClick={() => run(transcribed.map((p) => p.id))}
				>
					{t("tr.all", { n: transcribed.length })}
				</button>
			</div>

			{view === null && <p className="muted">{t("tr.none")}</p>}
			{view?.stale && <div className="banner small">{t("tr.stale")}</div>}
			{tr && tr.missing.length > 0 && (
				<div className="banner bad small">
					{t("tr.missing", { n: tr.missing.length })}
				</div>
			)}
			{tr && (
				<p className="muted">
					{t(`tr.${tr.register}` as "tr.formal")} ·{" "}
					{new Date(tr.created_at).toLocaleString()}
					{tr.edited ? ` · ${t("tr.edited")}` : ""} — {t("tr.editHint")}
				</p>
			)}

			{tr &&
				source?.blocks.map((b) => {
					const text = drafts[b.id] ?? byId.get(b.id) ?? "";
					return (
						<div key={b.id} className={`pair ${b.kind}`}>
							<div
								className="pair-src"
								lang={hasMyanmar(b.text) ? "my" : undefined}
							>
								{b.text}
							</div>
							{editing === b.id ? (
								<textarea
									// biome-ignore lint/a11y/noAutofocus: the user clicked this translation to edit it
									autoFocus
									lang={hasMyanmar(text) ? "my" : undefined}
									value={text}
									rows={Math.max(2, Math.ceil(text.length / 70))}
									onChange={(e) =>
										setDrafts((d) => ({ ...d, [b.id]: e.target.value }))
									}
								/>
							) : (
								<button
									type="button"
									className={`pair-tr ${missing.has(b.id) ? "missing" : ""} ${drafts[b.id] !== undefined ? "dirty" : ""}`}
									lang={hasMyanmar(text) ? "my" : undefined}
									onClick={() => setEditing(b.id)}
								>
									{text || (missing.has(b.id) ? "…" : "")}
								</button>
							)}
						</div>
					);
				})}

			{Object.keys(drafts).length > 0 && (
				<div className="save-bar">
					<span className="grow">{t("text.unsaved")}</span>
					<button
						type="button"
						onClick={() => {
							setDrafts({});
							setEditing(null);
						}}
					>
						{t("text.discard")}
					</button>
					<button type="button" className="primary" onClick={save}>
						{t("common.save")}
					</button>
				</div>
			)}
		</div>
	);
}
