import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Notify } from "../App";
import {
	type LayoutRow,
	type Page,
	type SplitAction,
	api,
	errorText,
	onAppEvent,
} from "../lib/api";
import { usePageImage } from "../lib/hooks";
import { useT } from "../lib/i18n";
import { Modal } from "./Dialogs";

type Choice = SplitAction | "keep";
interface Decision {
	choice: Choice;
	cut: number;
}

/** Cuts are kept away from the edges, as the backend does. */
const clampCut = (c: number) => Math.min(0.95, Math.max(0.05, c));

/** Where the click landed, as a fraction of the image width. */
function clickFraction(e: React.MouseEvent<HTMLElement>) {
	const r = e.currentTarget.getBoundingClientRect();
	return clampCut((e.clientX - r.left) / r.width);
}

function CutImage({
	pageId,
	kind,
	decision,
	onCut,
	alt,
}: {
	pageId: number;
	kind: "thumb" | "original";
	decision: Decision;
	onCut: ((cut: number) => void) | null;
	alt: string;
}) {
	const url = usePageImage(pageId, kind);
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

function Card({
	row,
	page,
	decision,
	onChange,
	onZoom,
	onUndo,
}: {
	row: LayoutRow;
	page: Page | undefined;
	decision: Decision;
	onChange: (d: Decision) => void;
	onZoom: () => void;
	onUndo: () => void;
}) {
	const t = useT();
	const locked = row.has_work || row.rotated;
	const label = `${page?.ordinal ?? ""}. ${page?.source_name ?? ""}`;
	return (
		<div className={`split-card ${decision.choice}`}>
			<CutImage
				pageId={row.page_id}
				kind="thumb"
				decision={decision}
				alt={label}
				onCut={
					locked || row.origin_part || decision.choice === "keep"
						? null
						: (cut) => onChange({ ...decision, cut })
				}
			/>
			<div className="small split-name" title={label}>
				{label}
			</div>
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
			) : locked ? (
				<div className="small muted">
					{t(row.has_work ? "split.hasWork" : "split.rotated")}
				</div>
			) : (
				<div className="row small">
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

/** Large view of one scan to place the cut precisely. */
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
					kind="original"
					decision={decision}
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
 * Review grid for two-page scans: every page with its proposed cut. Nothing
 * changes until Apply; pages with text are shown but never cut.
 */
export function SplitDialog({
	projectId,
	pages,
	notify,
	onChanged,
	onClose,
}: {
	projectId: number;
	pages: Page[];
	notify: Notify;
	onChanged: () => void;
	onClose: () => void;
}) {
	const t = useT();
	const [rows, setRows] = useState<LayoutRow[] | null>(null);
	const [progress, setProgress] = useState({ done: 0, total: 0 });
	const [decisions, setDecisions] = useState<Map<number, Decision>>(new Map());
	const [zoom, setZoom] = useState<number | null>(null);
	const [busy, setBusy] = useState(false);
	const [errors, setErrors] = useState<string[]>([]);
	const byId = useMemo(() => new Map(pages.map((p) => [p.id, p])), [pages]);
	// The parent re-renders often; its callbacks must not reload the grid
	// (that would throw away the user's choices).
	const parent = useRef({ notify, onClose });
	parent.current = { notify, onClose };

	const load = useCallback(async () => {
		try {
			const rs = await api.layoutRows(projectId);
			setRows(rs);
			setDecisions(
				new Map(
					rs.map((r) => [
						r.page_id,
						{
							choice:
								r.kind === "spread" &&
								!r.has_work &&
								!r.rotated &&
								!r.origin_part
									? "split"
									: "keep",
							cut: r.cut,
						},
					]),
				),
			);
		} catch (e) {
			parent.current.notify(errorText(e), true);
			parent.current.onClose();
		}
	}, [projectId]);

	useEffect(() => {
		const un = onAppEvent((e) => {
			if (e.kind === "layout_progress" && e.project_id === projectId)
				setProgress({ done: e.done, total: e.total });
		});
		load();
		return () => {
			un.then((f) => f());
		};
	}, [projectId, load]);

	const set = (id: number, d: Decision) =>
		setDecisions((m) => new Map(m).set(id, d));
	const editable = (rows ?? []).filter(
		(r) => !r.has_work && !r.rotated && !r.origin_part,
	);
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

	const apply = async () => {
		const items = editable.flatMap((r) => {
			const d = decisions.get(r.page_id);
			return d && d.choice !== "keep"
				? [{ page_id: r.page_id, action: d.choice, cut: d.cut }]
				: [];
		});
		setBusy(true);
		try {
			const rep = await api.splitPages(items);
			notify(t("split.applied", { n: rep.split, added: rep.added }));
			onChanged();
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
			onChanged();
			await load();
		} catch (e) {
			notify(errorText(e), true);
		} finally {
			setBusy(false);
		}
	};

	const zoomRow = rows?.find((r) => r.page_id === zoom);
	const zoomDecision = zoom === null ? undefined : decisions.get(zoom);
	return (
		<Modal title={t("split.title")} onClose={onClose} busy={busy} wide>
			<p className="small muted">{t("split.intro")}</p>
			{rows === null ? (
				<div className="import-progress">
					{t("split.checking", {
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
			) : (
				<>
					<div className="row split-bar">
						<button
							type="button"
							onClick={() =>
								setAll((r) => (r.kind === "spread" ? "split" : "keep"))
							}
						>
							{t("split.allSplit")}
						</button>
						<button type="button" onClick={() => setAll(() => "keep")}>
							{t("split.allKeep")}
						</button>
						<div className="grow" />
						<span className="small">
							{t("split.summary", {
								split: count("split"),
								front: count("front_cover"),
								keep: count("keep"),
							})}
						</span>
					</div>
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
						{rows.map((r) => {
							const d = decisions.get(r.page_id);
							return d ? (
								<Card
									key={r.page_id}
									row={r}
									page={byId.get(r.page_id)}
									decision={d}
									onChange={(n) => set(r.page_id, n)}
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
							disabled={busy || count("split") + count("front_cover") === 0}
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
