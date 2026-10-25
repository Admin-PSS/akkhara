import { useCallback, useEffect, useState } from "react";
import type { Notify } from "../App";
import {
	type ProjectSummary,
	type ProviderStatus,
	api,
	errorText,
} from "../lib/api";
import { useT } from "../lib/i18n";
import { EvalPanel } from "./EvalPanel";

export function Library({
	notify,
	onOpen,
	providers,
}: {
	notify: Notify;
	onOpen: (id: number, name: string) => void;
	providers: ProviderStatus[] | null;
}) {
	const t = useT();
	const [showEval, setShowEval] = useState(false);
	const [projects, setProjects] = useState<ProjectSummary[] | null>(null);
	const [name, setName] = useState("");
	const [renaming, setRenaming] = useState<{ id: number; name: string } | null>(
		null,
	);
	const [confirmDelete, setConfirmDelete] = useState<number | null>(null);

	const load = useCallback(() => {
		api
			.listProjects()
			.then(setProjects)
			.catch((e) => notify(t("common.error", { msg: errorText(e) }), true));
	}, [notify, t]);

	useEffect(load, []);

	const create = async () => {
		const n = name.trim();
		if (!n) return;
		try {
			const id = await api.createProject(n);
			setName("");
			onOpen(id, n);
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const rename = async () => {
		if (!renaming?.name.trim()) return;
		try {
			await api.renameProject(renaming.id, renaming.name);
			setRenaming(null);
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const remove = async (id: number) => {
		try {
			await api.deleteProject(id);
			setConfirmDelete(null);
			load();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	return (
		<main className="library">
			<div className="row">
				<h1 className="grow">{t("library.title")}</h1>
				{/* Dev tools only in dev builds (SPEC §11). */}
				{import.meta.env.DEV && (
					<button
						type="button"
						className="ghost small"
						onClick={() => setShowEval(true)}
					>
						{t("ev.open")}
					</button>
				)}
			</div>
			{showEval && (
				<EvalPanel
					providers={providers}
					notify={notify}
					onClose={() => setShowEval(false)}
				/>
			)}
			<form
				className="row"
				onSubmit={(e) => {
					e.preventDefault();
					create();
				}}
			>
				<input
					type="text"
					className="grow"
					lang="my"
					placeholder={t("library.namePlaceholder")}
					value={name}
					onChange={(e) => setName(e.target.value)}
				/>
				<button type="submit" className="primary" disabled={!name.trim()}>
					{t("library.create")}
				</button>
			</form>

			{projects?.length === 0 && <p className="empty">{t("library.empty")}</p>}

			<div className="cards">
				{projects?.map((p) => (
					<div className="card" key={p.id}>
						{renaming?.id === p.id ? (
							<form
								className="row"
								onSubmit={(e) => {
									e.preventDefault();
									rename();
								}}
							>
								<input
									type="text"
									className="grow"
									lang="my"
									value={renaming.name}
									// biome-ignore lint/a11y/noAutofocus: the user just asked to rename
									autoFocus
									onChange={(e) =>
										setRenaming({ id: p.id, name: e.target.value })
									}
								/>
								<button type="submit">{t("common.save")}</button>
							</form>
						) : (
							// biome-ignore lint/a11y/useKeyWithClickEvents: the Open button is the keyboard path
							<h3 lang="my" onClick={() => onOpen(p.id, p.name)}>
								{p.name}
							</h3>
						)}
						<div className="small muted">
							{t("library.pages", { n: p.page_count })} ·{" "}
							{t("library.transcribed", { n: p.transcribed_count })}
						</div>
						<div className="progress" aria-hidden>
							<div
								style={{
									width: `${p.page_count ? (100 * p.transcribed_count) / p.page_count : 0}%`,
								}}
							/>
						</div>
						{confirmDelete === p.id ? (
							<div className="banner bad small">
								<div lang="my">
									{t("common.confirmDelete", { name: p.name })}
								</div>
								<div className="row" style={{ marginTop: 6 }}>
									<button
										type="button"
										className="danger"
										onClick={() => remove(p.id)}
									>
										{t("common.yesDelete")}
									</button>
									<button type="button" onClick={() => setConfirmDelete(null)}>
										{t("common.cancel")}
									</button>
								</div>
							</div>
						) : (
							<div className="row">
								<button
									type="button"
									className="primary"
									onClick={() => onOpen(p.id, p.name)}
								>
									{t("common.open")}
								</button>
								<button
									type="button"
									onClick={() => setRenaming({ id: p.id, name: p.name })}
								>
									{t("common.rename")}
								</button>
								<div className="grow" />
								<button
									type="button"
									className="ghost danger"
									onClick={() => setConfirmDelete(p.id)}
								>
									{t("common.delete")}
								</button>
							</div>
						)}
					</div>
				))}
			</div>
		</main>
	);
}
