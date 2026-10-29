import { open } from "@tauri-apps/plugin-dialog";
import type { Notify } from "../App";
import {
	API_KEY_VARS,
	PROVIDER_NAMES,
	type ProviderId,
	type ProviderStatus,
	api,
	errorText,
} from "../lib/api";
import { useT } from "../lib/i18n";

const NAMES = PROVIDER_NAMES;

export function ProvidersDialog({
	providers,
	onRecheck,
	onClose,
	notify,
}: {
	providers: ProviderStatus[] | null;
	onRecheck: () => void;
	onClose: () => void;
	notify: Notify;
}) {
	const t = useT();

	const choose = async (id: ProviderId) => {
		const path = await open({
			multiple: false,
			directory: false,
			filters: [{ name: NAMES[id], extensions: ["exe", "cmd", ""] }],
		});
		if (typeof path !== "string") return;
		try {
			await api.setProviderPath(id, path);
			onRecheck();
		} catch (e) {
			notify(errorText(e), true);
		}
	};

	const auto = async (id: ProviderId) => {
		await api
			.setProviderPath(id, null)
			.catch((e) => notify(errorText(e), true));
		onRecheck();
	};

	return (
		// biome-ignore lint/a11y/useKeyWithClickEvents: Escape is handled on the dialog; this is the backdrop
		<div className="overlay" onClick={onClose}>
			<dialog
				open
				className="dialog"
				aria-label={t("setup.title")}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.key === "Escape" && onClose()}
			>
				<h2>{t("setup.title")}</h2>
				<p className="small muted">{t("setup.privacy")}</p>
				{providers === null && <p className="muted">…</p>}
				{providers?.map((p) => (
					<div className="provider" key={p.id}>
						<div className="row">
							<strong>{NAMES[p.id]}</strong>
							<span className={p.found ? "" : "error"}>
								{p.found ? `✓ ${t("setup.found")}` : t("setup.notFound")}
							</span>
							{p.version && <span className="small muted">{p.version}</span>}
							{!API_KEY_VARS[p.id] && (
								<div className="provider-actions">
									<button type="button" onClick={() => choose(p.id)}>
										{t("setup.choosePath")}
									</button>
									<button
										type="button"
										className="ghost"
										onClick={() => auto(p.id)}
									>
										{t("setup.autoPath")}
									</button>
								</div>
							)}
						</div>
						{p.path && <code>{p.path}</code>}
						{p.warning && (
							<div className="banner small">
								{/* The backend's note is English; show ours, translated. */}
								{p.id === "openai" || p.id === "gemini"
									? t("setup.experimental")
									: p.warning}
							</div>
						)}
						{!p.found && (
							<div className="small muted" style={{ marginTop: 4 }}>
								{API_KEY_VARS[p.id]
									? t("setup.apiHelp", { var: API_KEY_VARS[p.id] ?? "" })
									: t(
											(
												{
													claude: "setup.claudeHelp",
													codex: "setup.codexHelp",
													copilot: "setup.copilotHelp",
												} as const
											)[p.id as "claude" | "codex" | "copilot"],
										)}
							</div>
						)}
					</div>
				))}
				<div className="row" style={{ marginTop: 12 }}>
					<button type="button" onClick={onRecheck}>
						{t("setup.recheck")}
					</button>
					<div className="grow" />
					<button type="button" className="primary" onClick={onClose}>
						{t("common.close")}
					</button>
				</div>
			</dialog>
		</div>
	);
}
