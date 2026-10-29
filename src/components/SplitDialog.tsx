import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type LayoutItem,
	type LayoutRow,
	PROVIDER_NAMES,
	type Page,
	type ProviderId,
	type ProviderStatus,
	type Rotation,
	type SplitAction,
	api,
	errorText,
	onAppEvent,
} from "../lib/api";
import { useT } from "../lib/i18n";
import { Modal } from "./Dialogs";

type Choice = SplitAction | "keep";
interface Decision {
	choice: Choice;
	cut: number;
	rotate: Rotation;
}

/** Cuts are kept away from the edges, as the backend does. */
const clampCut = (c: number) => Math.min(0.95, Math.max(0.05, c));
const turn = (r: Rotation): Rotation => ((r + 90) % 360) as Rotation;

/** Where the click landed, as a fraction of the image width. */
function clickFraction(e: React.MouseEvent<HTMLElement>) {
	const r = e.currentTarget.getBoundingClientRect();
	return clampCut((e.clientX - r.left) / r.width);
}

/** The starting decision for a row: the AI's proposal, else the local one. */
function proposal(r: LayoutRow): Decision {
	const kind = r.ai?.kind ?? r.kind;
	const choice: Choice =
		r.has_work || r.origin_part
			? "keep"
			: kind === "spread"
				? "split"
				: kind === "wrap_cover"
					? "front_cover"
					: "keep";
	return { choice, cut: r.cut, rotate: r.proposed_rotate };
}

/** A page image turned as it will be; `max` is its longest side in px. */
function useTurned(pageId: number, rotate: Rotation, max: number) {
	const [url, setUrl] = useState<string | null>(null);
	useEffect(() => {
		let alive = true;
		let made: string | null = null;
		api
			.pageThumb(pageId, rotate, max)
			.then((buf) => {
				if (!alive) return;
				made = URL.createObjectURL(new Blob([buf]));
				setUrl(made);
			})
			.catch(() => alive && setUrl(null));
		return () => {
			alive = false;
			if (made) URL.revokeObjectURL(made);
		};
	}, [pageId, rotate, max]);
	return url;
}

function CutImage({
	pageId,
	decision,
	max,
	onCut,
	alt,
}: {
	pageId: number;
	decision: Decision;
	max: number;
	onCut: ((cut: number) => void) | null;
	alt: string;
}) {
	const url = useTurned(pageId, decision.rotate, max);
	const pct = `${(decision.cut * 100).toFixed(2)}%`;
	const content = (
		<>
			{url ? <img src={url} alt={alt} /> : <div className="split-img-wait" />}
			{decision.choice === "front_cover" && (
				<div className="split-shade" style={{ width: pct }} />
			)}
			{decision.choice !== "keep" && (
				<div className="split-line" style={{ left: pct }} />
			)}
		</>
	);
	return onCut ? (
		<button
			type="button"
			className="split-img"
			onClick={(e) => onCut(clickFraction(e))}
		>
			{content}
		</button>
	) : (
		<div className="split-img">{content}</div>
	);
}

/** Pages worth a look: the AI was unsure, or something is proposed. */
function needsLook(r: LayoutRow, d: Decision) {
	return (
		(r.ai !== null && !r.ai.confident) ||
		d.rotate !== r.rotate ||
		d.choice !== "split"
	);
}

function Card({
	row,
	page,
	decision,
	onChange,
	onTurn,
	onZoom,
	onUndo,
}: {
	row: LayoutRow;
	page: Page | undefined;
	decision: Decision;
	onChange: (d: Decision) => void;
	onTurn: () => void;
	onZoom: () => void;
	onUndo: () => void;
}) {
	const t = useT();
	const label = `${page?.ordinal ?? ""}. ${page?.source_name ?? ""}`;
	const editable = !row.has_work && !row.origin_part;
	return (
		<div className={`split-card ${decision.choice}`}>
			<CutImage
				pageId={row.page_id}
				decision={decision}
				max={480}
				alt={label}
				onCut={
					editable && decision.choice !== "keep"
						? (cut) => onChange({ ...decision, cut })
						: null
				}
			/>
			<div className="small split-name" title={label}>
				{label}
			</div>
			{row.ai && (
				<div
					className={`small ${row.ai.confident ? "muted" : "split-unsure"}`}
					title={row.ai.note}
				>
					{row.ai.confident ? "AI" : `⚠ ${t("split.aiUnsure")}`}
					{row.ai.rotate !== row.rotate &&
						` · ${t("split.aiTurn", { deg: row.ai.rotate })}`}
					{row.ai.note && ` · ${row.ai.note}`}
				</div>
			)}
			{row.origin_part ? (
				<div className="row small">
					<span className="muted">{t(`split.part.${row.origin_part}`)}</span>
					<div className="grow" />
					<button
						type="button"
						className="ghost"
						disabled={row.has_work}
						onClick={onUndo}
					>
						{t("split.undo")}
					</button>
				</div>
			) : row.has_work ? (
				<div className="small muted">{t("split.hasWork")}</div>
			) : (
				<div className="row small">
					<button
						type="button"
						title={t("split.rotate")}
						aria-label={t("split.rotate")}
						onClick={onTurn}
					>
						↻
					</button>
					<select
						aria-label={label}
						value={decision.choice}
						onChange={(e) =>
							onChange({ ...decision, choice: e.target.value as Choice })
						}
					>
						<option value="split">{t("split.split")}</option>
						<option value="keep">{t("split.keep")}</option>
						<option value="front_cover">{t("split.front")}</option>
					</select>
					{decision.choice !== "keep" && (
						<button type="button" className="ghost" onClick={onZoom}>
							{t("split.zoom")}
						</button>
					)}
				</div>
			)}
		</div>
	);
}

/** Large view of one page to place the cut precisely. */
function ZoomCut({
	row,
	page,
	decision,
	onChange,
	onClose,
}: {
	row: LayoutRow;
	page: Page | undefined;
	decision: Decision;
	onChange: (d: Decision) => void;
	onClose: () => void;
}) {
	const t = useT();
	const nudge = (d: number) =>
		onChange({ ...decision, cut: clampCut(decision.cut + d) });
	return (
		<Modal
			title={`${page?.ordinal ?? ""}. ${page?.source_name ?? ""}`}
			onClose={onClose}
			wide
		>
			<div className="split-zoom">
				<CutImage
					pageId={row.page_id}
					decision={decision}
					max={1800}
					alt={page?.source_name ?? ""}
					onCut={(cut) => onChange({ ...decision, cut })}
				/>
			</div>
			<div className="row" style={{ marginTop: 10 }}>
				<button
					type="button"
					aria-label={t("split.nudgeLeft")}
					onClick={() => nudge(-0.0025)}
				>
					‹
				</button>
				<span className="small">
					{t("split.cutAt", { pct: (decision.cut * 100).toFixed(1) })}
				</span>
				<button
					type="button"
					aria-label={t("split.nudgeRight")}
					onClick={() => nudge(0.0025)}
				>
					›
				</button>
				<div className="grow" />
				<button type="button" className="primary" onClick={onClose}>
					{t("common.close")}
				</button>
			</div>
		</Modal>
	);
}

/**
 * Review grid for page layout: every page turned and cut as proposed (by the
 * AI check if it ran, else by the local spine finder). Nothing changes until
 * Apply; pages with text are shown but never changed.
 */
export function SplitDialog({
	projectId,
	pages,
	providers,
	settings,
	notify,
	onChanged,
	onClose,
}: {
	projectId: number;
	pages: Page[];
	providers: ProviderStatus[] | null;
	settings: Settings;
	notify: Notify;
	onChanged: () => void;
	onClose: () => void;
}) {
	const t = useT();
	const [rows, setRows] = useState<LayoutRow[] | null>(null);
	const [progress, setProgress] = useState({ done: 0, total: 0 });
	const [decisions, setDecisions] = useState<Map<number, Decision>>(new Map());
	const touched = useRef(new Set<number>());
	const [zoom, setZoom] = useState<number | null>(null);
	const [busy, setBusy] = useState(false);
	const [errors, setErrors] = useState<string[]>([]);
	const [onlyLook, setOnlyLook] = useState(false);
	const [ai, setAi] = useState<{ done: number; total: number } | null>(null);
	const found = (providers ?? []).filter((p) => p.found).map((p) => p.id);
	const saved = settings["run.provider"] as ProviderId | undefined;
	const [aiProvider, setAiProvider] = useState<ProviderId | null>(
		saved && found.includes(saved) ? saved : (found[0] ?? null),
	);
	const byId = useMemo(() => new Map(pages.map((p) => [p.id, p])), [pages]);
	// The parent re-renders often; its callbacks must not reload the grid
	// (that would throw away the user's choices).
	const parent = useRef({ notify, onClose, onChanged, t });
	parent.current = { notify, onClose, onChanged, t };

	const load = useCallback(async () => {
		try {
			const rs = await api.layoutRows(projectId);
			setRows(rs);
			// Keep what the user changed by hand; take new proposals for the rest.
			setDecisions((old) => {
				const n = new Map<number, Decision>();
				for (const r of rs) {
					const mine = old.get(r.page_id);
					n.set(
						r.page_id,
						mine && touched.current.has(r.page_id) ? mine : proposal(r),
					);
				}
				return n;
			});
		} catch (e) {
			parent.current.notify(errorText(e), true);
			parent.current.onClose();
		}
	}, [projectId]);

	useEffect(() => {
		const un = onAppEvent((e) => {
			if (e.kind === "layout_progress" && e.project_id === projectId)
				setProgress({ done: e.done, total: e.total });
			if (e.kind === "layout_ai_progress" && e.project_id === projectId)
				setAi({ done: e.done, total: e.total });
			if (e.kind === "layout_ai_done" && e.project_id === projectId) {
				setAi(null);
				setErrors(e.errors);
				parent.current.notify(
					parent.current.t("split.aiDone", { n: e.checked }),
				);
				load();
			}
		});
		load();
		return () => {
			un.then((f) => f());
		};
	}, [projectId, load]);

	const set = (id: number, d: Decision) => {
		touched.current.add(id);
		setDecisions((m) => new Map(m).set(id, d));
	};
	const turnPage = async (id: number) => {
		const d = decisions.get(id);
		if (!d) return;
		const rotate = turn(d.rotate);
		set(id, { ...d, rotate });
		try {
			const g = await api.layoutCut(id, rotate);
			setDecisions((m) => {
				const cur = m.get(id);
				return cur && cur.rotate === rotate
					? new Map(m).set(id, { ...cur, cut: g.cut })
					: m;
			});
		} catch (e) {
			notify(errorText(e), true);
		}
	};
	const editable = (rows ?? []).filter((r) => !r.has_work && !r.origin_part);
	const setAll = (choice: (r: LayoutRow) => Choice) =>
		setDecisions((m) => {
			const n = new Map(m);
			for (const r of editable) {
				const d = n.get(r.page_id);
				if (d) n.set(r.page_id, { ...d, choice: choice(r) });
			}
			return n;
		});
	const count = (c: Choice) =>
		editable.filter((r) => decisions.get(r.page_id)?.choice === c).length;
	const turned = editable.filter(
		(r) => decisions.get(r.page_id)?.rotate !== r.rotate,
	).length;
	const items: LayoutItem[] = editable.flatMap((r) => {
		const d = decisions.get(r.page_id);
		if (!d || (d.choice === "keep" && d.rotate === r.rotate)) return [];
		return [
			{
				page_id: r.page_id,
				rotate: d.rotate,
				action: d.choice === "keep" ? null : d.choice,
				cut: d.cut,
			},
		];
	});

	const apply = async () => {
		setBusy(true);
		try {
			const rep = await api.applyLayout(items);
			notify(
				t("split.applied", {
					n: rep.split,
					added: rep.added,
					rot: rep.rotated,
				}),
			);
			parent.current.onChanged();
			touched.current.clear();
			if (rep.errors.length) {
				setErrors(rep.errors);
				await load();
			} else onClose();
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			setBusy(false);
		}
	};

	const undo = async (pageId: number) => {
		setBusy(true);
		try {
			await api.unsplitPage(pageId);
			notify(t("split.undone"));
			parent.current.onChanged();
			await load();
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			setBusy(false);
		}
	};

	const startAi = async () => {
		if (!aiProvider) return;
		setErrors([]);
		const model = aiProvider === saved ? settings["run.model"] || null : null;
		try {
			setAi({ done: 0, total: editable.length });
			await api.layoutAiStart(
				projectId,
				editable.map((r) => r.page_id),
				aiProvider,
				model,
			);
		} catch (e) {
			setAi(null);
			notify(errorText(e), true);
		}
	};

	const shown = (rows ?? []).filter((r) => {
		const d = decisions.get(r.page_id);
		return !onlyLook || (d !== undefined && needsLook(r, d));
	});
	const zoomRow = rows?.find((r) => r.page_id === zoom);
	const zoomDecision = zoom === null ? undefined : decisions.get(zoom);
	const bar = (done: number, total: number) => (
		<div className="progress">
			<div style={{ width: `${total ? (100 * done) / total : 3}%` }} />
		</div>
	);
	return (
		<Modal title={t("split.title")} onClose={onClose} busy={busy} wide>
			<p className="small muted">{t("split.intro")}</p>
			{rows === null ? (
				<div className="import-progress">
					{t("split.checking", {
						done: progress.done,
						total: progress.total || "…",
					})}
					{bar(progress.done, progress.total)}
				</div>
			) : (
				<>
					<div className="row split-bar">
						{ai ? (
							<>
								<span className="small">
									{t("split.aiChecking", { done: ai.done, total: ai.total })}
								</span>
								<div style={{ width: 160 }}>{bar(ai.done, ai.total)}</div>
								<button type="button" onClick={() => api.layoutAiCancel()}>
									{t("common.cancel")}
								</button>
							</>
						) : (
							<>
								<select
									aria-label={t("run.provider")}
									value={aiProvider ?? ""}
									onChange={(e) => setAiProvider(e.target.value as ProviderId)}
									disabled={!found.length}
								>
									{found.map((p) => (
										<option key={p} value={p}>
											{PROVIDER_NAMES[p]}
										</option>
									))}
								</select>
								<button
									type="button"
									className="primary"
									disabled={!aiProvider || !editable.length}
									onClick={startAi}
								>
									{t("split.aiCheck", { n: editable.length })}
								</button>
							</>
						)}
						<button
							type="button"
							onClick={() =>
								setAll((r) =>
									(r.ai?.kind ?? r.kind) === "spread" ? "split" : "keep",
								)
							}
						>
							{t("split.allSplit")}
						</button>
						<button type="button" onClick={() => setAll(() => "keep")}>
							{t("split.allKeep")}
						</button>
						<label className="small row">
							<input
								type="checkbox"
								checked={onlyLook}
								onChange={(e) => setOnlyLook(e.target.checked)}
							/>
							{t("split.onlyLook")}
						</label>
						<div className="grow" />
						<span className="small">
							{t("split.summary", {
								split: count("split"),
								front: count("front_cover"),
								keep: count("keep"),
								rot: turned,
							})}
						</span>
					</div>
					<p className="small muted">{t("split.aiHint")}</p>
					{errors.length > 0 && (
						<div className="banner bad small">
							{t("split.errors")}
							<ul>
								{errors.map((e) => (
									<li key={e}>{e}</li>
								))}
							</ul>
						</div>
					)}
					<div className="split-grid">
						{shown.map((r) => {
							const d = decisions.get(r.page_id);
							return d ? (
								<Card
									key={r.page_id}
									row={r}
									page={byId.get(r.page_id)}
									decision={d}
									onChange={(n) => set(r.page_id, n)}
									onTurn={() => turnPage(r.page_id)}
									onZoom={() => setZoom(r.page_id)}
									onUndo={() => undo(r.page_id)}
								/>
							) : null;
						})}
					</div>
					<div className="row" style={{ marginTop: 12 }}>
						<div className="grow" />
						<button type="button" onClick={onClose} disabled={busy}>
							{t("common.cancel")}
						</button>
						<button
							type="button"
							className="primary"
							disabled={busy || ai !== null || items.length === 0}
							onClick={apply}
						>
							{busy ? <span className="spinner" /> : null}
							{t("split.apply")}
						</button>
					</div>
				</>
			)}
			{zoomRow && zoomDecision && (
				<ZoomCut
					row={zoomRow}
					page={byId.get(zoomRow.page_id)}
					decision={zoomDecision}
					onChange={(n) => set(zoomRow.page_id, n)}
					onClose={() => setZoom(null)}
				/>
			)}
		</Modal>
	);
}
