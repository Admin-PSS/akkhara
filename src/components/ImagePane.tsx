import { useRef, useState } from "react";
import {
	type Block,
	type Crop,
	PREP_ENHANCE,
	PREP_NONE,
	type Page,
	type PrepSettings,
	api,
} from "../lib/api";
import { usePageImage } from "../lib/hooks";
import { useT } from "../lib/i18n";

type View = "prepared" | "original" | "clean";

const MAX_DESKEW = 8;

/** A turn in degrees, signed, as shown next to the Straighten buttons. */
function degrees(v: number): string {
	return `${v > 0 ? "+" : v < 0 ? "−" : ""}${Math.abs(v).toFixed(2)}°`;
}

export function ImagePane({
	page,
	activeBlock,
	selectedCount,
	onPrep,
	onDelete,
}: {
	page: Page;
	activeBlock: Block | null;
	selectedCount: number;
	onPrep: (prep: PrepSettings, toSelected: boolean) => void;
	onDelete: () => void;
}) {
	const t = useT();
	const [view, setView] = useState<View>("prepared");
	const [zoom, setZoom] = useState<number | "fit">("fit");
	const [natural, setNatural] = useState<{ w: number; h: number } | null>(null);
	const [cropping, setCropping] = useState(false);
	const [drag, setDrag] = useState<{
		x0: number;
		y0: number;
		x1: number;
		y1: number;
	} | null>(null);
	const [contrast, setContrast] = useState(page.prep.contrast);
	const [detecting, setDetecting] = useState(false);
	const [straightenNote, setStraightenNote] = useState<string | null>(null);
	const stageRef = useRef<HTMLDivElement>(null);

	const prepKey = JSON.stringify(page.prep);
	const kind = cropping ? "rotated" : view;
	const url = usePageImage(page.id, kind, kind === "original" ? "" : prepKey);
	const prep = page.prep;
	const set = (patch: Partial<PrepSettings>) =>
		onPrep({ ...prep, ...patch }, false);
	const deskew = prep.deskew ?? 0;
	const setDeskew = (v: number) => {
		setStraightenNote(null);
		const r = Math.round(v * 100) / 100;
		set({ deskew: Math.max(-MAX_DESKEW, Math.min(MAX_DESKEW, r)) });
	};
	const autoStraighten = async () => {
		setDetecting(true);
		setStraightenNote(null);
		try {
			const turn = await api.detectDeskew(page.id);
			if (turn === null) setStraightenNote(t("prep.straightenNone"));
			else if (turn !== deskew) set({ deskew: turn });
		} catch (e) {
			setStraightenNote(String(e));
		} finally {
			setDetecting(false);
		}
	};

	const width = zoom === "fit" || !natural ? undefined : natural.w * zoom;
	const stageStyle: React.CSSProperties =
		zoom === "fit"
			? {
					width: "calc(100% - 24px)",
					aspectRatio: natural ? `${natural.w} / ${natural.h}` : undefined,
				}
			: { width };

	const fraction = (e: React.PointerEvent) => {
		const r = stageRef.current?.getBoundingClientRect();
		if (!r) return { x: 0, y: 0 };
		return {
			x: Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)),
			y: Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)),
		};
	};

	const finishCrop = () => {
		if (!drag) return;
		const c: Crop = {
			x: Math.min(drag.x0, drag.x1),
			y: Math.min(drag.y0, drag.y1),
			w: Math.abs(drag.x1 - drag.x0),
			h: Math.abs(drag.y1 - drag.y0),
		};
		setDrag(null);
		if (c.w > 0.02 && c.h > 0.02) {
			set({ crop: c });
			setCropping(false);
			setView("prepared");
		}
	};

	const box = drag
		? {
				left: `${Math.min(drag.x0, drag.x1) * 100}%`,
				top: `${Math.min(drag.y0, drag.y1) * 100}%`,
				width: `${Math.abs(drag.x1 - drag.x0) * 100}%`,
				height: `${Math.abs(drag.y1 - drag.y0) * 100}%`,
			}
		: cropping && prep.crop
			? {
					left: `${prep.crop.x * 100}%`,
					top: `${prep.crop.y * 100}%`,
					width: `${prep.crop.w * 100}%`,
					height: `${prep.crop.h * 100}%`,
				}
			: null;

	// Regions refer to the image the provider saw: the prepared one.
	const region = view === "prepared" && !cropping ? activeBlock?.region : null;

	return (
		<>
			<div className="pane-bar">
				<div className="seg">
					<button
						type="button"
						className={view === "prepared" ? "on" : ""}
						onClick={() => setView("prepared")}
					>
						{t("image.prepared")}
					</button>
					<button
						type="button"
						className={view === "original" ? "on" : ""}
						onClick={() => setView("original")}
					>
						{t("image.original")}
					</button>
					<button
						type="button"
						className={view === "clean" ? "on" : ""}
						title={t("image.cleanHint")}
						onClick={() => setView("clean")}
					>
						{t("image.clean")}
					</button>
				</div>
				<div className="grow" />
				<button
					type="button"
					className="icon"
					title={t("image.zoomOut")}
					onClick={() =>
						setZoom((z) => Math.max(0.1, (z === "fit" ? 1 : z) / 1.25))
					}
				>
					−
				</button>
				<button type="button" onClick={() => setZoom("fit")}>
					{t("image.fit")}
				</button>
				<button
					type="button"
					className="icon"
					title={t("image.zoomIn")}
					onClick={() =>
						setZoom((z) => Math.min(6, (z === "fit" ? 1 : z) * 1.25))
					}
				>
					+
				</button>
				<span className="small muted">
					{zoom === "fit" ? "" : `${Math.round(zoom * 100)}%`}
				</span>
			</div>

			<div className="viewport">
				<div
					ref={stageRef}
					className="stage"
					style={{ ...stageStyle, cursor: cropping ? "crosshair" : undefined }}
					onPointerDown={(e) => {
						if (!cropping) return;
						(e.target as HTMLElement).setPointerCapture(e.pointerId);
						const f = fraction(e);
						setDrag({ x0: f.x, y0: f.y, x1: f.x, y1: f.y });
					}}
					onPointerMove={(e) => {
						if (!drag) return;
						const f = fraction(e);
						setDrag({ ...drag, x1: f.x, y1: f.y });
					}}
					onPointerUp={finishCrop}
				>
					{url && (
						<img
							src={url}
							alt={page.source_name}
							onLoad={(e) =>
								setNatural({
									w: e.currentTarget.naturalWidth,
									h: e.currentTarget.naturalHeight,
								})
							}
							draggable={false}
						/>
					)}
					{region && (
						<div
							className="region"
							style={{
								left: `${region.x * 100}%`,
								top: `${region.y * 100}%`,
								width: `${region.w * 100}%`,
								height: `${region.h * 100}%`,
							}}
						/>
					)}
					{box && <div className="crop-box" style={box} />}
				</div>
			</div>

			<div className="prep">
				<div className="row">
					<strong className="small">{t("prep.title")}</strong>
					<button
						type="button"
						className="icon"
						title={t("prep.rotateLeft")}
						onClick={() =>
							set({ rotate: (prep.rotate + 270) % 360, crop: null })
						}
					>
						⟲
					</button>
					<button
						type="button"
						className="icon"
						title={t("prep.rotateRight")}
						onClick={() =>
							set({ rotate: (prep.rotate + 90) % 360, crop: null })
						}
					>
						⟳
					</button>
					<button
						type="button"
						className={cropping ? "primary" : ""}
						onClick={() => setCropping((c) => !c)}
					>
						{t("prep.crop")}
					</button>
					{prep.crop && (
						<button
							type="button"
							className="ghost"
							onClick={() => set({ crop: null })}
						>
							{t("prep.clearCrop")}
						</button>
					)}
					<div className="grow" />
					<button
						type="button"
						className="ghost danger small"
						onClick={onDelete}
					>
						{t("ws.deletePage")}
					</button>
				</div>
				{cropping && <div className="small muted">{t("prep.cropHint")}</div>}
				<div className="row small">
					<span>{t("prep.straighten")}</span>
					<button
						type="button"
						className="icon"
						title={t("prep.straightenLess")}
						onClick={() => setDeskew(deskew - 0.1)}
						disabled={deskew <= -MAX_DESKEW}
					>
						↶
					</button>
					<span className="prep-deg">{degrees(deskew)}</span>
					<button
						type="button"
						className="icon"
						title={t("prep.straightenMore")}
						onClick={() => setDeskew(deskew + 0.1)}
						disabled={deskew >= MAX_DESKEW}
					>
						↷
					</button>
					<button type="button" onClick={autoStraighten} disabled={detecting}>
						{t("prep.straightenAuto")}
					</button>
					{deskew !== 0 && (
						<button
							type="button"
							className="ghost"
							onClick={() => setDeskew(0)}
						>
							{t("prep.straightenReset")}
						</button>
					)}
					{straightenNote && <span className="muted">{straightenNote}</span>}
				</div>
				<div className="row small">
					<label>
						<input
							type="checkbox"
							checked={prep.grayscale}
							onChange={(e) => set({ grayscale: e.target.checked })}
						/>
						{t("prep.grayscale")}
					</label>
					<label>
						<input
							type="checkbox"
							checked={prep.auto_levels}
							onChange={(e) => set({ auto_levels: e.target.checked })}
						/>
						{t("prep.autoLevels")}
					</label>
					<label>
						<input
							type="checkbox"
							checked={prep.upscale}
							onChange={(e) => set({ upscale: e.target.checked })}
						/>
						{t("prep.upscale")}
					</label>
					<label>
						<input
							type="checkbox"
							checked={prep.sharpen}
							onChange={(e) => set({ sharpen: e.target.checked })}
						/>
						{t("prep.sharpen")}
					</label>
					<label title={t("prep.tilesHint")}>
						{t("prep.tiles")}
						<select
							value={prep.tiles ?? 0}
							onChange={(e) => set({ tiles: Number(e.target.value) })}
						>
							<option value={0}>{t("prep.tilesOff")}</option>
							<option value={1}>{t("prep.tilesAuto")}</option>
							{[2, 3, 4, 5, 6].map((n) => (
								<option key={n} value={n}>
									{n}
								</option>
							))}
						</select>
					</label>
					<label>
						{t("prep.contrast")}
						<input
							type="range"
							min={-50}
							max={80}
							step={5}
							value={contrast}
							onChange={(e) => setContrast(Number(e.target.value))}
							onPointerUp={() =>
								contrast !== prep.contrast && set({ contrast })
							}
							onKeyUp={() => contrast !== prep.contrast && set({ contrast })}
						/>
						<span className="muted">{contrast}</span>
					</label>
				</div>
				<div className="row small">
					<button
						type="button"
						onClick={() =>
							onPrep(
								{
									...PREP_ENHANCE,
									rotate: prep.rotate,
									deskew,
									crop: prep.crop,
								},
								false,
							)
						}
					>
						{t("prep.enhance")}
					</button>
					<button
						type="button"
						onClick={() =>
							onPrep(
								{
									...PREP_NONE,
									rotate: prep.rotate,
									deskew,
									crop: prep.crop,
								},
								false,
							)
						}
					>
						{t("prep.none")}
					</button>
					{selectedCount > 1 && (
						<button
							type="button"
							onClick={() => onPrep({ ...prep, crop: null }, true)}
						>
							{t("prep.applyTo", { n: selectedCount })}
						</button>
					)}
				</div>
			</div>
		</>
	);
}
