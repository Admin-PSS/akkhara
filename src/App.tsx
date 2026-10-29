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

/** Burmese text fonts; each falls back to bundled Noto for missing glyphs. */
const MY_FONTS = {
	pyidaungsu: '"Akkhara Pyidaungsu", "Akkhara Noto"',
	noto: '"Akkhara Noto"',
	padauk: '"Akkhara Padauk", "Akkhara Noto"',
} as const;
type MyFont = keyof typeof MY_FONTS;

function useMyFont(font: MyFont) {
	useEffect(() => {
		document.documentElement.style.setProperty("--my-font", MY_FONTS[font]);
	}, [font]);
}

/** Whether Pyidaungsu is installed; null while checking. */
function usePyidaungsuInstalled() {
	const [installed, setInstalled] = useState<boolean | null>(null);
	useEffect(() => {
		new FontFace("akkhara-probe", "local(Pyidaungsu)").load().then(
			() => setInstalled(true),
			() => setInstalled(false),
		);
	}, []);
	return installed;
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
	const savedFont = settings["ui.myfont"] ?? "";
	const myFont: MyFont =
		savedFont in MY_FONTS ? (savedFont as MyFont) : "pyidaungsu";
	useMyFont(myFont);
	const pyidaungsu = usePyidaungsuInstalled();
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
					<select
						aria-label={t("settings.myFont")}
						title={t("settings.myFont")}
						value={myFont}
						onChange={(e) => setSetting("ui.myfont", e.target.value)}
					>
						<option value="pyidaungsu">
							Pyidaungsu
							{pyidaungsu === false && ` (${t("settings.notInstalled")})`}
						</option>
						<option value="noto">Noto Sans Myanmar</option>
						<option value="padauk">Padauk</option>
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
