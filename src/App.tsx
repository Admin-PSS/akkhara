import { useCallback, useEffect, useState } from "react";
import { Library } from "./components/Library";
import { ProvidersDialog } from "./components/ProvidersDialog";
import { Workspace } from "./components/Workspace";
import { type ProviderStatus, api, errorText } from "./lib/api";
import { I18nProvider, type Lang, translate } from "./lib/i18n";

export type Notify = (message: string, isError?: boolean) => void;
export type Settings = Record<string, string>;

type View =
	| { kind: "library" }
	| { kind: "workspace"; projectId: number; name: string };

function useTheme(theme: string) {
	useEffect(() => {
		const media = window.matchMedia("(prefers-color-scheme: dark)");
		const apply = () => {
			const dark = theme === "dark" || (theme !== "light" && media.matches);
			document.documentElement.dataset.theme = dark ? "dark" : "light";
		};
		apply();
		media.addEventListener("change", apply);
		return () => media.removeEventListener("change", apply);
	}, [theme]);
}

export function App() {
	const [settings, setSettings] = useState<Settings>({});
	const [view, setView] = useState<View>({ kind: "library" });
	const [providers, setProviders] = useState<ProviderStatus[] | null>(null);
	const [showProviders, setShowProviders] = useState(false);
	const [toast, setToast] = useState<{ text: string; err: boolean } | null>(
		null,
	);

	const lang: Lang = settings["ui.lang"] === "my" ? "my" : "en";
	const theme = settings["ui.theme"] ?? "system";
	useTheme(theme);
	useEffect(() => {
		document.documentElement.lang = lang;
	}, [lang]);

	const notify: Notify = useCallback((text, err = false) => {
		setToast({ text, err });
		window.setTimeout(
			() => setToast((t) => (t?.text === text ? null : t)),
			err ? 7000 : 2500,
		);
	}, []);

	const setSetting = useCallback(
		(key: string, value: string) => {
			setSettings((s) => ({ ...s, [key]: value }));
			api.setSetting(key, value).catch((e) => notify(errorText(e), true));
		},
		[notify],
	);

	const checkProviders = useCallback(() => {
		setProviders(null);
		api
			.providerStatus()
			.then(setProviders)
			.catch((e) => notify(errorText(e), true));
	}, [notify]);

	useEffect(() => {
		api
			.getSettings()
			.then(setSettings)
			.catch(() => {});
		checkProviders();
	}, [checkProviders]);

	const noneFound = providers !== null && !providers.some((p) => p.found);
	const t = (
		k: Parameters<typeof translate>[1],
		v?: Record<string, string | number>,
	) => translate(lang, k, v);

	return (
		<I18nProvider lang={lang}>
			<div className="app">
				<header className="topbar">
					<div className="brand">
						<span>Akkhara</span>
						<span className="my" lang="my">
							အက္ခရာ
						</span>
						<span className="tag">{t("app.tagline")}</span>
					</div>
					<div className="grow" />
					<button
						type="button"
						className="ghost"
						onClick={() => setShowProviders(true)}
					>
						{providers === null
							? "…"
							: noneFound
								? `⚠ ${t("setup.title")}`
								: t("setup.title")}
					</button>
					<div className="seg" title={t("settings.language")}>
						<button
							type="button"
							className={lang === "en" ? "on" : ""}
							onClick={() => setSetting("ui.lang", "en")}
						>
							English
						</button>
						<button
							type="button"
							lang="my"
							className={lang === "my" ? "on" : ""}
							onClick={() => setSetting("ui.lang", "my")}
						>
							မြန်မာ
						</button>
					</div>
					<select
						aria-label={t("settings.theme")}
						value={theme}
						onChange={(e) => setSetting("ui.theme", e.target.value)}
					>
						<option value="system">{t("settings.system")}</option>
						<option value="light">{t("settings.light")}</option>
						<option value="dark">{t("settings.dark")}</option>
					</select>
				</header>

				{noneFound && view.kind === "library" && (
					<div className="banner bad" style={{ margin: "10px 16px" }}>
						{t("setup.none")}{" "}
						<button type="button" onClick={() => setShowProviders(true)}>
							{t("setup.title")}
						</button>
					</div>
				)}

				{view.kind === "library" ? (
					<Library
						providers={providers}
						notify={notify}
						onOpen={(id, name) =>
							setView({ kind: "workspace", projectId: id, name })
						}
					/>
				) : (
					<Workspace
						key={view.projectId}
						projectId={view.projectId}
						name={view.name}
						providers={providers}
						settings={settings}
						setSetting={setSetting}
						notify={notify}
						onBack={() => setView({ kind: "library" })}
						onShowProviders={() => setShowProviders(true)}
					/>
				)}

				{showProviders && (
					<ProvidersDialog
						providers={providers}
						onRecheck={checkProviders}
						onClose={() => setShowProviders(false)}
						notify={notify}
					/>
				)}
				{toast && (
					<output className={`toast ${toast.err ? "err" : ""}`}>
						{toast.text}
					</output>
				)}
			</div>
		</I18nProvider>
	);
}
