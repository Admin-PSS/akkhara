import { useCallback, useEffect, useRef, useState } from "react";
import type { Notify } from "../App";
import {
	type Block,
	type ChatMessage,
	type Citation,
	type Page,
	type ProviderId,
	type Run,
	type Task,
	api,
	errorText,
} from "../lib/api";
import { type Key, useLang, useT } from "../lib/i18n";
import { hasMyanmar } from "../lib/text";

type Scope = "page" | "selected" | "all";

/** Answer text with [p3:b2] markers turned into citation buttons. */
function AnswerText({
	text,
	citations,
	onJump,
}: { text: string; citations: Citation[]; onJump: (c: Citation) => void }) {
	const byRef = new Map(citations.map((c) => [c.ref, c]));
	const parts = text.split(/(\[[^\]]+\])/g);
	return (
		<div className="answer" lang={hasMyanmar(text) ? "my" : undefined}>
			{parts.map((part, i) => {
				// "[p3:b2]" or a list "[p3:b2, p3:b4]": chips only if every item is a known ref.
				const refs = part.startsWith("[")
					? part
							.slice(1, -1)
							.split(/[,;]/)
							.map((r) => byRef.get(r.trim()))
					: [];
				const known = refs.filter((c): c is Citation => !!c);
				if (refs.length && known.length === refs.length) {
					return known.map((c) => (
						<button
							key={`${i}-${c.ref}`}
							type="button"
							className="cite"
							onClick={() => onJump(c)}
							title={c.ref}
						>
							{c.ref}
						</button>
					));
				}
				return <span key={`${i}-${part}`}>{part}</span>;
			})}
		</div>
	);
}

/** Stage F: actions and Q&A over the document, answers cite paragraphs. */
export function AnalysisPanel({
	projectId,
	pages,
	active,
	activeBlock,
	selected,
	runs,
	choice,
	notify,
	onJump,
	onGlossaryChanged,
	onClose,
}: {
	projectId: number;
	pages: Page[];
	active: Page | null;
	activeBlock: Block | null;
	selected: Set<number>;
	runs: Run[];
	choice: { provider: ProviderId; model: string | null } | null;
	notify: Notify;
	onJump: (c: Citation) => void;
	onGlossaryChanged: () => void;
	onClose: () => void;
}) {
	const t = useT();
	const lang = useLang();
	const [messages, setMessages] = useState<ChatMessage[]>([]);
	const [question, setQuestion] = useState("");
	const [scope, setScope] = useState<Scope>("all");
	const listRef = useRef<HTMLDivElement>(null);

	const load = useCallback(async () => {
		try {
			setMessages((await api.chat(projectId)).messages);
		} catch (e) {
			notify(errorText(e), true);
		}
	}, [projectId, notify]);

	const analyzeRuns = runs.filter((r) => r.stage === "analyze");
	const thinking = analyzeRuns.some(
		(r) => r.status === "queued" || r.status === "running",
	);
	const lastDone = analyzeRuns.find((r) => r.finished_at)?.id;
	// biome-ignore lint/correctness/useExhaustiveDependencies: reload when an analysis finishes
	useEffect(() => {
		load();
	}, [load, lastDone]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: scroll on new messages
	useEffect(() => {
		listRef.current?.scrollTo({ top: listRef.current.scrollHeight });
	}, [messages.length, thinking]);

	const pageIds =
		scope === "all"
			? pages.map((p) => p.id)
			: scope === "selected"
				? [...selected]
				: active
					? [active.id]
					: [];

	const send = async (task: Task, q = "") => {
		if (!choice) return;
		const focus =
			task === "explain" && active && activeBlock
				? [`p${active.ordinal}:${activeBlock.id}`]
				: [];
		const ids = task === "explain" && active ? [active.id] : pageIds;
		try {
			await api.analyze(
				projectId,
				ids,
				task,
				q,
				focus,
				choice.provider,
				choice.model,
				// A question typed in Burmese gets a Burmese answer.
				task === "ask" && hasMyanmar(q) ? "my" : lang,
			);
			setQuestion("");
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const addTerm = async (term: string, translation: string, note: string) => {
		try {
			await api.glossaryUpsert(projectId, term, translation, note);
			notify(t("gl.added"));
			onGlossaryChanged();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const label = (m: ChatMessage) => {
		const task = m.data.task ?? "ask";
		if (task === "ask") return m.content;
		return t(`an.task.${task}` as Key, {
			refs: (m.data.focus ?? []).join(", "),
		});
	};

	return (
		<aside className="analysis" aria-label={t("an.title")}>
			<div className="pane-bar">
				<strong>{t("an.title")}</strong>
				<div className="grow" />
				<button
					type="button"
					className="ghost"
					onClick={() => api.newChat(projectId).then(load)}
				>
					{t("an.newChat")}
				</button>
				<button
					type="button"
					className="icon ghost"
					onClick={onClose}
					aria-label={t("common.close")}
				>
					✕
				</button>
			</div>
			<div className="pane-bar small">
				<label className="row">
					{t("an.scope")}
					<select
						value={scope}
						onChange={(e) => setScope(e.target.value as Scope)}
					>
						<option value="page">{t("run.scopePage")}</option>
						<option value="selected" disabled={!selected.size}>
							{t("run.scopeSelected", { n: selected.size })}
						</option>
						<option value="all">
							{t("run.scopeAll", { n: pages.length })}
						</option>
					</select>
				</label>
			</div>
			<div className="row small" style={{ padding: "6px 8px" }}>
				<button
					type="button"
					disabled={!choice || thinking}
					onClick={() => send("summarize")}
				>
					{t("an.summarize")}
				</button>
				<button
					type="button"
					disabled={!choice || thinking || !activeBlock}
					title={activeBlock ? undefined : t("an.explainHint")}
					onClick={() => send("explain")}
				>
					{t("an.explain")}
				</button>
				<button
					type="button"
					disabled={!choice || thinking}
					onClick={() => send("glossary")}
				>
					{t("an.glossary")}
				</button>
				<button
					type="button"
					disabled={!choice || thinking}
					onClick={() => send("pali")}
				>
					{t("an.pali")}
				</button>
			</div>

			<div className="chat" ref={listRef}>
				{!messages.length && <p className="muted small">{t("an.empty")}</p>}
				{messages.map((m) => (
					<div key={m.id} className={`msg ${m.role}`}>
						{m.role === "user" ? (
							<div lang={hasMyanmar(m.content) ? "my" : undefined}>
								{label(m)}
							</div>
						) : m.role === "error" ? (
							<div className="error">{m.content}</div>
						) : (
							<>
								<AnswerText
									text={m.content}
									citations={m.data.citations ?? []}
									onJump={onJump}
								/>
								{(m.data.terms ?? []).length > 0 && (
									<table className="terms">
										<tbody>
											{(m.data.terms ?? []).map((term) => (
												<tr key={term.term}>
													<td lang="my">{term.term}</td>
													<td>
														{term.translation}
														{term.note && (
															<div className="muted">{term.note}</div>
														)}
													</td>
													<td>
														<button
															type="button"
															className="small"
															onClick={() =>
																addTerm(term.term, term.translation, term.note)
															}
														>
															+ {t("an.addTerm")}
														</button>
													</td>
												</tr>
											))}
										</tbody>
									</table>
								)}
							</>
						)}
					</div>
				))}
				{thinking && (
					<div className="msg assistant muted">{t("an.thinking")}</div>
				)}
			</div>

			<form
				className="row ask"
				onSubmit={(e) => {
					e.preventDefault();
					if (question.trim()) send("ask", question);
				}}
			>
				<textarea
					className="grow"
					lang="my"
					rows={2}
					placeholder={t("an.placeholder")}
					value={question}
					onChange={(e) => setQuestion(e.target.value)}
					onKeyDown={(e) => {
						if (e.key === "Enter" && !e.shiftKey) {
							e.preventDefault();
							if (question.trim()) send("ask", question);
						}
					}}
				/>
				<button
					type="submit"
					className="primary"
					disabled={!choice || thinking || !question.trim()}
				>
					{t("an.ask")}
				</button>
			</form>
		</aside>
	);
}
