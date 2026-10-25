import { type ReactNode, createContext, useContext } from "react";
import { type Key, en } from "./en";
import { my } from "./my";

export type Lang = "en" | "my";
export type { Key };

const catalogs: Record<Lang, Record<Key, string>> = { en, my };

export function translate(
	lang: Lang,
	key: Key,
	vars?: Record<string, string | number>,
): string {
	let s = catalogs[lang][key] ?? en[key] ?? key;
	if (vars) {
		for (const [k, v] of Object.entries(vars))
			s = s.replaceAll(`{${k}}`, String(v));
	}
	return s;
}

const LangContext = createContext<Lang>("en");

export function I18nProvider({
	lang,
	children,
}: { lang: Lang; children: ReactNode }) {
	return <LangContext.Provider value={lang}>{children}</LangContext.Provider>;
}

export function useT() {
	const lang = useContext(LangContext);
	return (key: Key, vars?: Record<string, string | number>) =>
		translate(lang, key, vars);
}

export function useLang(): Lang {
	return useContext(LangContext);
}
