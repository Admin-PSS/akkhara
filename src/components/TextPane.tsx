import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Notify, Settings } from "../App";
import {
	type Block,
	type Page,
	type ProviderId,
	type Run,
	type Version,
	api,
	errorText,
} from "../lib/api";
import { type Key, useT } from "../lib/i18n";
import { type Span, hasMyanmar, segment } from "../lib/text";
import { Corrections } from "./Corrections";
import { TranslationPane } from "./TranslationPane";

type Tab = "transcript" | "corrected" | "translation" | "notes";

interface Target {
	blockId: string;
	index: number;
}

function BlockText({
	block,
	warnings,
	focus,
}: { block: Block; warnings: Span[]; focus: number | null }) {
	const t = useT();
	const spans: Span[] = [
		...block.uncertain.flatMap((u, index) =>
			u.utf16
				? [
						{
							start: u.utf16[0],
							end: u.utf16[1],
							kind: "uncertain" as const,
							index,
							title: u.alternatives.length
								? t("text.maybe", { alts: u.alternatives.join(" / ") })
								: undefined,
						},
					]
				: [],
		),
		...warnings,
	];
	return (
		<>
			{segment(block.text, spans).map((seg, i) => {
				const u = seg.spans.find((s) => s.kind === "uncertain");
				const w = seg.spans.find((s) => s.kind === "warning");
				if (!u && !w) return <span key={`${i}-${seg.text}`}>{seg.text}</span>;
				return (
					<mark
						key={`${i}-${seg.text}`}
						className={`${u ? "uncertain" : "warning"} ${u && u.index === focus ? "focus" : ""}`}
						title={u?.title ?? (w ? t("text.latinWarning") : undefined)}
						data-uncertain={u?.index}
					>
						{seg.text}
					</mark>
				);
			})}
			{block.illegible && (
				<span className="chip illegible">{t("text.illegible")}</span>
			)}
		</>
	);
}

export function TextPane({
	page,
	runs,
	refreshKey,
	notify,
	onActiveBlock,
	choice,
	settings,
	setSetting,
	pages,
	jump,
}: {
	page: Page;
	pages: Page[];
	/** Jump to a block (from an analysis citation); `n` changes per jump. */
	jump: { blockId: string; n: number } | null;
	runs: Run[];
	refreshKey: number;
	notify: Notify;
	onActiveBlock: (b: Block | null) => void;
	choice: { provider: ProviderId; model: string | null } | null;
	settings: Settings;
	setSetting: (k: string, v: string) => void;
}) {
	const t = useT();
	const [tab, setTab] = useState<Tab>("transcript");
	const [version, setVersion] = useState<Version | null | undefined>(undefined);
	const [versions, setVersions] = useState<Version[]>([]);
	const [drafts, setDrafts] = useState<Record<string, string>>({});
	const [editing, setEditing] = useState<string | null>(null);
	const [focus, setFocus] = useState<number>(-1);
	const [showHistory, setShowHistory] = useState(false);
	const bodyRef = useRef<HTMLDivElement>(null);

	// Citation jump: show the transcript, select the block, scroll and flash.
	// biome-ignore lint/correctness/useExhaustiveDependencies: jump.n is the trigger
	useEffect(() => {
		if (!jump || !version) return;
		const b = version.blocks.find((x) => x.id === jump.blockId);
		if (!b) return;
		setTab("transcript");
		onActiveBlock(b);
		requestAnimationFrame(() => {
			const el = bodyRef.current?.querySelector(
				`[data-block="${jump.blockId}"]`,
			);
			el?.scrollIntoView({ block: "center", behavior: "smooth" });
			el?.classList.add("flash");
			setTimeout(() => el?.classList.remove("flash"), 1600);
		});
	}, [jump?.n, version?.id]);

	const load = useCallback(async () => {
		try {
			const [v, vs] = await Promise.all([
				api.currentVersion(page.id),
				api.listVersions(page.id),
			]);
			setVersion(v);
			setVersions(vs);
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [page.id, notify]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: refreshKey is the trigger
	useEffect(() => {
		load();
	}, [load, refreshKey]);

	const dirtyEdits = useMemo(
		() =>
			version
				? Object.entries(drafts)
						.filter(
							([id, text]) =>
								version.blocks.find((b) => b.id === id)?.text !== text,
						)
						.map(([id, text]) => ({ id, text }))
				: [],
		[drafts, version],
	);
	const dirty = dirtyEdits.length > 0;

	const save = useCallback(async () => {
		if (!version || !dirty) return;
		try {
			const v = await api.saveEdit(page.id, version.id, dirtyEdits);
			setDrafts({});
			setEditing(null);
			setVersion(v);
			setVersions(await api.listVersions(page.id));
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [version, dirty, dirtyEdits, page.id, notify]);

	// Never lose typed text: save pending edits when leaving the page.
	const pending = useRef({ dirtyEdits, version });
	pending.current = { dirtyEdits, version };
	useEffect(
		() => () => {
			const { dirtyEdits: d, version: v } = pending.current;
			if (v && d.length)
				api
					.saveEdit(v.page_id, v.id, d)
					.catch((e) => notify(errorText(e), true));
		},
		[notify],
	);

	const targets: Target[] = useMemo(
		() =>
			version?.blocks.flatMap((b) =>
				b.uncertain.map((_, index) => ({ blockId: b.id, index })),
			) ?? [],
		[version],
	);

	const step = useCallback(
		(dir: 1 | -1) => {
			if (!targets.length) return;
			const next = (focus + dir + targets.length) % targets.length;
			setFocus(next);
			const tg = targets[next];
			if (!tg) return;
			const block = version?.blocks.find((b) => b.id === tg.blockId) ?? null;
			onActiveBlock(block);
			bodyRef.current
				?.querySelector(
					`[data-block="${tg.blockId}"] [data-uncertain="${tg.index}"]`,
				)
				?.scrollIntoView({ block: "center", behavior: "smooth" });
		},
		[targets, focus, version, onActiveBlock],
	);

	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (e.key === "F8") {
				e.preventDefault();
				step(e.shiftKey ? -1 : 1);
			} else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
				e.preventDefault();
				save();
			} else if (e.key === "Escape" && editing) {
				setEditing(null);
			}
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, [step, save, editing]);

	// Blocks the normalizer flagged as Zawgyi (typed or pasted text).
	const zawgyiBlocks = useMemo(
		() => [
			...new Set(
				version?.meta.warnings
					.filter((w) => w.kind.startsWith("zawgyi"))
					.map((w) => w.block_id) ?? [],
			),
		],
		[version],
	);

	// Only on request: convert flagged blocks into drafts for the user to save.
	const convertZawgyi = async () => {
		if (!version) return;
		try {
			const next: Record<string, string> = { ...drafts };
			for (const id of zawgyiBlocks) {
				const b = version.blocks.find((x) => x.id === id);
				if (b) next[id] = await api.fromZawgyi(drafts[id] ?? b.text);
			}
			setDrafts(next);
			notify(t("zg.converted"));
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const copyPage = async () => {
		const text =
			version?.blocks.map((b) => drafts[b.id] ?? b.text).join("\n") ?? "";
		await navigator.clipboard.writeText(text);
		notify(t("ws.copied"));
	};

	const run = version?.run_id
		? runs.find((r) => r.id === version.run_id)
		: undefined;
	const newer = versions.find(
		(v) =>
			v.stage === "normalize" && version && v.id > version.id && !v.is_current,
	);
	const visibleChanges = version?.meta.changes.filter((c) => c.visible) ?? [];
	const invisibleCount =
		(version?.meta.changes.length ?? 0) - visibleChanges.length;
	const focusTarget = targets[focus];

	return (
		<>
			<div className="tabs" role="tablist">
				<button
					type="button"
					role="tab"
					className={tab === "transcript" ? "on" : ""}
					onClick={() => setTab("transcript")}
				>
					{t("text.transcript")}
				</button>
				<button
					type="button"
					role="tab"
					className={tab === "corrected" ? "on" : ""}
					onClick={() => setTab("corrected")}
				>
					{t("text.corrected")}
				</button>
				<button
					type="button"
					role="tab"
					className={tab === "translation" ? "on" : ""}
					onClick={() => setTab("translation")}
				>
					{t("text.translation")}
				</button>
				<button
					type="button"
					role="tab"
					className={tab === "notes" ? "on" : ""}
					onClick={() => setTab("notes")}
				>
					{t("text.notes")}
				</button>
			</div>

			{version && (
				<div className="pane-bar">
					{targets.length > 0 && (
						<>
							<button
								type="button"
								className="icon"
								onClick={() => step(-1)}
								title="Shift+F8"
							>
								↑
							</button>
							<span className="small">
								{t("text.uncertainNav", {
									i: focus >= 0 ? focus + 1 : "–",
									n: targets.length,
								})}
							</span>
							<button
								type="button"
								className="icon"
								onClick={() => step(1)}
								title="F8"
							>
								↓
							</button>
						</>
					)}
					<div className="grow" />
					<button type="button" onClick={copyPage}>
						{t("text.copyPage")}
					</button>
					<div style={{ position: "relative" }}>
						<button
							type="button"
							onClick={() => setShowHistory((s) => !s)}
							aria-expanded={showHistory}
						>
							{t("text.history")} ({versions.length})
						</button>
						{showHistory && (
							<div
								className="dialog"
								style={{
									position: "absolute",
									right: 0,
									top: "110%",
									width: 320,
									zIndex: 20,
									padding: 8,
								}}
							>
								{versions.map((v) => (
									<div
										key={v.id}
										className="row small"
										style={{
											padding: "4px 0",
											borderBottom: "1px solid var(--line)",
										}}
									>
										<span className="grow">
											{t(`text.stage.${v.stage}` as Key)} ·{" "}
											{new Date(v.created_at).toLocaleString()}
										</span>
										{v.is_current ? (
											<span className="chip">{t("text.current")}</span>
										) : (
											<button
												type="button"
												onClick={async () => {
													await api
														.setCurrentVersion(v.id)
														.catch((e) => notify(errorText(e), true));
													setShowHistory(false);
													setDrafts({});
													load();
												}}
											>
												{t("text.useVersion")}
											</button>
										)}
									</div>
								))}
							</div>
						)}
					</div>
				</div>
			)}

			<div className="text-body" ref={bodyRef}>
				{version === undefined && <p className="muted">…</p>}
				{version === null && <p className="empty">{t("text.empty")}</p>}

				{version && tab === "transcript" && (
					<>
						{newer && page.edited && (
							<div className="banner small">
								{t("text.newer")}{" "}
								<button type="button" onClick={() => setShowHistory(true)}>
									{t("text.showNewer")}
								</button>
							</div>
						)}
						{version.meta.crosscheck && (
							<div className="banner small">
								{t("cc.banner", {
									name: `${version.meta.crosscheck.provider_b} ${version.meta.crosscheck.model_b ?? ""}`.trim(),
									pct: (100 * version.meta.crosscheck.agreement).toFixed(1),
									n: version.meta.crosscheck.disagreements,
								})}
							</div>
						)}
						{version.meta.needs_review && (
							<div className="banner bad small">{t("text.needsReview")}</div>
						)}
						{version.meta.changes.length > 0 && (
							<details className="changes">
								<summary>
									{t("text.normalized", { n: visibleChanges.length })}
									{invisibleCount > 0 &&
										` · ${t("text.invisible", { n: invisibleCount })}`}
								</summary>
								{visibleChanges.map((c, i) => (
									<div
										className="change-row"
										key={`${c.block_id}-${c.at}-${i}`}
									>
										<span className="muted">{c.rule}</span>
										<code lang="my">{c.before || "∅"}</code>→
										<code lang="my">{c.after || "∅"}</code>
									</div>
								))}
							</details>
						)}
						{version.meta.warnings.some(
							(w) => w.kind === "latin_in_myanmar_word",
						) && (
							<div className="banner bad small">{t("text.latinWarning")}</div>
						)}
						{zawgyiBlocks.length > 0 && (
							<div className="banner bad small row">
								<span className="grow">{t("zg.warning")}</span>
								<button type="button" onClick={convertZawgyi}>
									{t("zg.convert")}
								</button>
							</div>
						)}
						<p className="small muted">{t("text.editHint")}</p>

						{version.blocks.map((b) => {
							const draft = drafts[b.id];
							const text = draft ?? b.text;
							const isDirty = draft !== undefined && draft !== b.text;
							const warnings: Span[] = version.meta.warnings
								.filter((w) => w.block_id === b.id)
								.map((w) => ({
									start: w.utf16[0],
									end: w.utf16[1],
									kind: "warning",
								}));
							return (
								<div
									key={b.id}
									data-block={b.id}
									className={`block ${b.kind} ${editing === b.id ? "active" : ""} ${isDirty ? "dirty" : ""}`}
									lang={hasMyanmar(text) ? "my" : undefined}
								>
									{editing !== b.id && (
										// A real button so keyboard users can open a block for editing.
										<button
											type="button"
											className="block-view"
											onClick={() => {
												setEditing(b.id);
												onActiveBlock(b);
											}}
										>
											{isDirty ? (
												text
											) : (
												<BlockText
													block={b}
													warnings={warnings}
													focus={
														focusTarget?.blockId === b.id
															? focusTarget.index
															: null
													}
												/>
											)}
										</button>
									)}
									{editing === b.id && (
										<textarea
											// biome-ignore lint/a11y/noAutofocus: the user clicked this block to edit it
											autoFocus
											lang="my"
											value={text}
											rows={Math.max(2, Math.ceil(text.length / 60))}
											onChange={(e) =>
												setDrafts((d) => ({ ...d, [b.id]: e.target.value }))
											}
										/>
									)}
								</div>
							);
						})}

						{version.meta.raw_text && (
							<details className="changes" open={version.meta.needs_review}>
								<summary>raw</summary>
								<pre style={{ whiteSpace: "pre-wrap" }}>
									{version.meta.raw_text}
								</pre>
							</details>
						)}
					</>
				)}

				{tab === "translation" && (
					<TranslationPane
						page={page}
						pages={pages}
						runs={runs}
						refreshKey={refreshKey}
						choice={choice}
						settings={settings}
						setSetting={setSetting}
						notify={notify}
					/>
				)}

				{tab === "corrected" && (
					<Corrections
						page={page}
						runs={runs}
						refreshKey={refreshKey}
						choice={choice}
						settings={settings}
						setSetting={setSetting}
						notify={notify}
						onApplied={() => {
							setDrafts({});
							load();
						}}
					/>
				)}

				{version && tab === "notes" && (
					<div className="small">
						{version.meta.notes ? (
							<p lang="my">{version.meta.notes}</p>
						) : (
							<p className="muted">{t("text.notesEmpty")}</p>
						)}
						{version.meta.parse_notes.map((n) => (
							<p key={n} className="muted">
								{n}
							</p>
						))}
						<p className="muted">
							{version.meta.page_language.join(", ")} ·{" "}
							{version.meta.script_encoding_seen ?? ""}
							{run && (
								<>
									{" · "}
									{run.provider} {run.model ?? ""} ·{" "}
									{t(`run.mode.${run.mode}` as Key)} ·{" "}
									{t("text.prompt", { v: run.prompt_version })}
								</>
							)}
						</p>
					</div>
				)}
			</div>

			{dirty && (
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
						{t("common.save")} (Ctrl+S)
					</button>
				</div>
			)}
		</>
	);
}
