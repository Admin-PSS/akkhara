import { useEffect, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	MODES,
	type Mode,
	type ModelInfo,
	PROVIDER_NAMES,
	type Page,
	type ProviderId,
	type ProviderStatus,
	type Run,
	api,
	errorText,
} from "../lib/api";
import { useTick } from "../lib/hooks";
import { type Key, useT } from "../lib/i18n";
import { elapsed } from "../lib/text";

type Scope = "page" | "selected" | "all";

const modelCache = new Map<ProviderId, ModelInfo[]>();

export function RunBar({
	pages,
	active,
	selected,
	runs,
	providers,
	settings,
	setSetting,
	notify,
	onShowProviders,
	onChoice,
}: {
	pages: Page[];
	active: Page | null;
	selected: Set<number>;
	runs: Run[];
	providers: ProviderStatus[] | null;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
	notify: Notify;
	onShowProviders: () => void;
	onChoice: (c: { provider: ProviderId; model: string | null } | null) => void;
}) {
	const t = useT();
	const found = providers?.filter((p) => p.found) ?? [];
	const saved = settings["run.provider"] as ProviderId | undefined;
	const provider: ProviderId | undefined = found.some((p) => p.id === saved)
		? saved
		: found[0]?.id;
	const [models, setModels] = useState<ModelInfo[]>([]);
	const [scope, setScope] = useState<Scope>("page");
	const [showJobs, setShowJobs] = useState(false);
	// Second reading for a cross-check: "off", "other" (same model, other
	// preparation) or "provider|model". Phase 4: Opus is the best partner,
	// Codex mostly adds noise for Burmese (dev/phase-4-*.md).
	const [check, setCheck] = useState(settings["run.crosscheck"] || "off");
	const [codexDefault, setCodexDefault] = useState<string | null>(null);
	const mode = (settings["run.mode"] as Mode) ?? "print";

	useEffect(() => {
		if (!provider) return;
		const cached = modelCache.get(provider);
		if (cached) {
			setModels(cached);
			return;
		}
		api
			.listModels(provider)
			.then((m) => {
				modelCache.set(provider, m);
				setModels(m);
			})
			.catch((e) => notify(errorText(e), true));
	}, [provider, notify]);

	const savedModel = settings["run.model"];
	const model =
		models.find((m) => m.id === savedModel && savedModel)?.id ??
		models.find((m) => m.default)?.id ??
		models[0]?.id ??
		null;

	// Other stages (correction) run with the same provider and model.
	useEffect(() => {
		onChoice(provider ? { provider, model } : null);
	}, [provider, model, onChoice]);

	useEffect(() => {
		if (!found.some((p) => p.id === "codex") || codexDefault !== null) return;
		const cached = modelCache.get("codex");
		const pick = (ms: ModelInfo[]) =>
			setCodexDefault(ms.find((m) => m.default)?.id ?? ms[0]?.id ?? "");
		if (cached) pick(cached);
		else
			api
				.listModels("codex")
				.then((ms) => {
					modelCache.set("codex", ms);
					pick(ms);
				})
				.catch(() => setCodexDefault(""));
	}, [found, codexDefault]);

	const targetIds =
		scope === "all"
			? pages.map((p) => p.id)
			: scope === "selected"
				? [...selected]
				: active
					? [active.id]
					: [];
	const busy = runs.some(
		(r) => r.status === "queued" || r.status === "running",
	);
	useTick(busy);

	const transcribe = async () => {
		if (!provider || !targetIds.length) return;
		try {
			if (check === "off") {
				await api.transcribe(targetIds, provider, model, null, mode);
			} else if (check === "other") {
				await api.crosscheck(
					targetIds,
					provider,
					model,
					mode,
					provider,
					model,
					"other",
				);
			} else {
				const [pb, mb] = check.split("|") as [ProviderId, string];
				await api.crosscheck(
					targetIds,
					provider,
					model,
					mode,
					pb,
					mb || null,
					"same",
				);
			}
			setShowJobs(true);
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const pageName = (id: number) => {
		const p = pages.find((x) => x.id === id);
		return p ? `${p.ordinal}. ${p.source_name}` : `#${id}`;
	};

	if (providers !== null && !found.length) {
		return (
			<div className="runbar">
				<div className="row">
					<span className="error">{t("run.noProvider")}</span>
					<button type="button" onClick={onShowProviders}>
						{t("setup.title")}
					</button>
				</div>
			</div>
		);
	}

	return (
		<div className="runbar">
			<div className="row">
				<label>
					{t("run.provider")}
					<select
						value={provider ?? ""}
						onChange={(e) => {
							setSetting("run.provider", e.target.value);
							setSetting("run.model", "");
						}}
					>
						{found.map((p) => (
							<option key={p.id} value={p.id}>
								{PROVIDER_NAMES[p.id]}
							</option>
						))}
					</select>
				</label>
				<label>
					{t("run.model")}
					<select
						value={model ?? ""}
						onChange={(e) => setSetting("run.model", e.target.value)}
					>
						{models.map((m) => (
							<option key={m.id} value={m.id}>
								{m.label}
							</option>
						))}
					</select>
				</label>
				<label>
					{t("run.mode")}
					<select
						value={mode}
						onChange={(e) => setSetting("run.mode", e.target.value)}
					>
						{MODES.map((m) => (
							<option key={m} value={m}>
								{t(`run.mode.${m}` as Key)}
							</option>
						))}
					</select>
				</label>
				<select
					value={scope}
					onChange={(e) => setScope(e.target.value as Scope)}
					aria-label="Scope"
				>
					<option value="page">{t("run.scopePage")}</option>
					<option value="selected" disabled={!selected.size}>
						{t("run.scopeSelected", { n: selected.size })}
					</option>
					<option value="all">{t("run.scopeAll", { n: pages.length })}</option>
				</select>
				<label title={t("cc.hint")}>
					{t("cc.label")}
					<select
						value={check}
						onChange={(e) => {
							setCheck(e.target.value);
							setSetting("run.crosscheck", e.target.value);
						}}
					>
						<option value="off">{t("cc.off")}</option>
						<option value="other">{t("cc.other")}</option>
						{found.some((p) => p.id === "claude") &&
							(modelCache.get("claude") ?? models)
								.filter((m) => provider !== "claude" || m.id !== model)
								.filter((m) => m.id !== "fable")
								.map((m) => (
									<option key={m.id} value={`claude|${m.id}`}>
										Claude {m.id}
									</option>
								))}
						{found.some((p) => p.id === "codex") && provider !== "codex" && (
							<option value={`codex|${codexDefault ?? ""}`}>
								Codex ({t("cc.noisy")})
							</option>
						)}
					</select>
				</label>
				<button
					type="button"
					className="primary"
					disabled={!provider || !targetIds.length}
					onClick={transcribe}
				>
					{check === "off" ? t("run.transcribe") : t("cc.run")}
				</button>
				{(provider === "openai" || provider === "gemini") && (
					<span className="small" style={{ color: "var(--warn)" }}>
						{t("setup.experimental")}
					</span>
				)}
				{provider === "codex" && (
					<span className="small" style={{ color: "var(--warn)" }}>
						{t("run.codexNote")}
					</span>
				)}
				<div className="grow" />
				<button
					type="button"
					className="ghost"
					onClick={() => setShowJobs((s) => !s)}
					aria-expanded={showJobs}
				>
					{t("run.jobs")} (
					{
						runs.filter((r) => r.status === "queued" || r.status === "running")
							.length
					}
					) {showJobs ? "▾" : "▸"}
				</button>
			</div>

			{showJobs && (
				<div className="jobs">
					{!runs.length && (
						<div className="job small muted">{t("run.noJobs")}</div>
					)}
					{runs.slice(0, 40).map((r) => (
						<div className="job" key={r.id}>
							<span className={`st-${r.status}`}>
								{t(`run.status.${r.status}` as Key)}
							</span>
							<span title={r.error ?? undefined}>
								{t(`run.stage.${r.stage}` as Key)} · {pageName(r.page_id)} ·{" "}
								{r.provider} {r.model ?? ""}
								{r.error && <span className="error"> — {r.error}</span>}
							</span>
							<span className="muted">
								{elapsed(r.started_at, r.finished_at)}
							</span>
							<span>
								{(r.status === "queued" || r.status === "running") && (
									<button
										type="button"
										onClick={() =>
											api
												.cancelRun(r.id)
												.catch((e) => notify(errorText(e), true))
										}
									>
										{t("run.cancel")}
									</button>
								)}
								{(r.status === "failed" || r.status === "cancelled") && (
									<button
										type="button"
										onClick={() =>
											api
												.retryRun(r.id)
												.catch((e) => notify(errorText(e), true))
										}
									>
										{t("run.retry")}
									</button>
								)}
							</span>
						</div>
					))}
				</div>
			)}
		</div>
	);
}
