import { useEffect, useState } from "react";
import { type ImageKind, api } from "./api";

/**
 * Object URL for a page image fetched through the typed command. `key`
 * changes (e.g. new prep settings) refetch; old URLs are revoked.
 */
export function usePageImage(
	pageId: number | null,
	kind: ImageKind,
	key = "",
): string | null {
	const [url, setUrl] = useState<string | null>(null);
	// biome-ignore lint/correctness/useExhaustiveDependencies: `key` is the refetch trigger
	useEffect(() => {
		if (pageId === null) {
			setUrl(null);
			return;
		}
		let alive = true;
		let made: string | null = null;
		api
			.pageImage(pageId, kind)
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
	}, [pageId, kind, key]);
	return url;
}

/** Re-render every second while `active` (for elapsed timers). */
export function useTick(active: boolean) {
	const [, set] = useState(0);
	useEffect(() => {
		if (!active) return;
		const id = setInterval(() => set((n) => n + 1), 1000);
		return () => clearInterval(id);
	}, [active]);
}
