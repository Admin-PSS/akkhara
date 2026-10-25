import { useCallback, useEffect, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type Corrections as Data,
	type Page,
	type ProviderId,
	type Run,
	type Standard,
	api,
	errorText,
} from "../lib/api";
import { type Key, useLang, useT } from "../lib/i18n";

/**
 * Stage D review: propose corrections, then accept or reject each one.
 * Nothing in the text changes until the user applies accepted proposals.
 */
export function Corrections({
	page,
	runs,
	refreshKey,
	choice,
	settings,
	setSetting,
	notify,
	onApplied,
}: {
	page: Page;
	runs: Run[];
	refreshKey: number;
	choice: { provider: ProviderId; model: string | null } | null;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	notify: Notify;
	onApplied: () => void;
}) {
	const t = useT();
	const lang = useLang();
	const [data, setData] = useState<Data | null | undefined>(undefined);
	const [accepted, setAccepted] = useState<Set<number>>(new Set());
	const standard = (settings["correct.standard"] as Standard) || "mlc";

	const load = useCallback(async () => {
		try {
			const d = await api.listCorrections(page.id);
			setData(d);
			// Start from earlier decisions; undecided proposals start unticked.
			setAccepted(
				new Set(d?.proposals.filter((p) => p.accepted).map((p) => p.id) ?? []),
			);
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [page.id, notify]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: refreshKey is the trigger
	useEffect(() => {
		load();
	}, [load, refreshKey]);

	const running = runs.some(
		(r) =>
			r.page_id === page.id &&
			r.stage === "correct" &&
			(r.status === "queued" || r.status === "running"),
	);
	// Reload when a correction run for this page finishes.
	const lastDone = runs.find(
		(r) =>
			r.page_id === page.id &&
			r.stage === "correct" &&
			r.status === "succeeded",
	)?.id;
	// biome-ignore lint/correctness/useExhaustiveDependencies: lastDone is the trigger
	useEffect(() => {
		load();
	}, [lastDone]);

	const propose = async () => {
		if (!choice) return;
		try {
			const r = await api.correct(
				[page.id],
				choice.provider,
				choice.model,
				standard,
				lang,
			);
			if (!r.length) notify(t("corr.needText"), true);
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const apply = async () => {
		if (!data) return;
		try {
			const r = await api.applyCorrections(page.id, data.run.id, [...accepted]);
			notify(t("corr.applied", { applied: r.applied, skipped: r.skipped }));
			onApplied();
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const toggle = (id: number) =>
		setAccepted((s) => {
			const n = new Set(s);
			n.has(id) ? n.delete(id) : n.add(id);
			return n;
		});

	const live = data?.proposals.filter((p) => !p.stale) ?? [];
	const changed =
		data &&
		data.current_version_id !== data.base_version_id &&
		data.proposals.some((p) => p.accepted === null);

	return (
		<div className="small">
			<div className="row" style={{ marginBottom: 8 }}>
				<label className="row">
					{t("corr.standard")}
					<select
						value={standard}
						onChange={(e) => setSetting("correct.standard", e.target.value)}
					>
						<option value="mlc">{t("corr.mlc")}</option>
						<option value="keep_original">{t("corr.keep")}</option>
					</select>
				</label>
				<button
					type="button"
					className="primary"
					disabled={!choice || running || page.status === "none"}
					onClick={propose}
				>
					{running ? t("corr.running") : t("corr.run")}
				</button>
			</div>

			{data === null && <p className="muted">{t("corr.none")}</p>}
			{data && data.proposals.length === 0 && (
				<p className="muted">{t("corr.empty")}</p>
			)}
			{data && changed && data.proposals.length > 0 && (
				<div className="banner small">{t("corr.changed")}</div>
			)}
			{data && data.dropped.length > 0 && (
				<p className="muted">{t("corr.dropped", { n: data.dropped.length })}</p>
			)}

			{data?.proposals.map((p) => (
				<label key={p.id} className={`proposal ${p.stale ? "stale" : ""}`}>
					<input
						type="checkbox"
						disabled={p.stale}
						checked={accepted.has(p.id) && !p.stale}
						onChange={() => toggle(p.id)}
					/>
					<div className="grow">
						<div lang="my" className="diff">
							<span className="muted">
								{p.context_before && `…${p.context_before}`}
							</span>
							<del>{p.before}</del>
							<ins>{p.after}</ins>
							<span className="muted">
								{p.context_after && `${p.context_after}…`}
							</span>
						</div>
						<div className="muted">
							<span className="chip">{t(`corr.kind.${p.kind}` as Key)}</span>{" "}
							{p.reason}
						</div>
						{p.stale && p.accepted ? (
							<div className="ok-text">✓ {t("corr.appliedOne")}</div>
						) : p.stale ? (
							<div className="error">{t("corr.stale")}</div>
						) : null}
					</div>
				</label>
			))}

			{live.length > 0 && (
				<div className="row" style={{ marginTop: 10 }}>
					<button
						type="button"
						onClick={() => setAccepted(new Set(live.map((p) => p.id)))}
					>
						{t("corr.acceptAll")}
					</button>
					<button type="button" onClick={() => setAccepted(new Set())}>
						{t("corr.rejectAll")}
					</button>
					<div className="grow" />
					<button type="button" className="primary" onClick={apply}>
						{t("corr.apply", {
							n: live.filter((p) => accepted.has(p.id)).length,
						})}
					</button>
				</div>
			)}
		</div>
	);
}
