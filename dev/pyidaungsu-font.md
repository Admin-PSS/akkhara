# Pyidaungsu font in the app (2026-10-29)

## Done

- Burmese text prefers **Pyidaungsu** when it is installed. It is loaded with
  `local()` only and is not bundled, because its license is unclear. When it
  is missing, text falls back to the bundled Noto Sans Myanmar.
- New header picker, "Burmese font": Pyidaungsu (default) / Noto Sans
  Myanmar / Padauk. It is stored as the `ui.myfont` setting. Pyidaungsu shows
  "(not installed)" when a `FontFace("local(Pyidaungsu)")` probe fails.
- Pyidaungsu added to the DOCX export font list (frontend and `docx::FONTS`).
- **Bug fixed:** `src/assets/fonts/NotoSansMyanmar-{Regular,Bold}.ttf` had
  been GitHub HTML pages since Phase 1, not fonts. Noto never loaded, and
  Burmese text fell back to system fonts. They are replaced with
  notofonts.github.io hinted TTF v2.107 (OFL, same license file).
- The header tagline no longer wraps; it is hidden below 860px width.

## Verified

- `bun run check`, `bun test` (24 pass), `cargo fmt --check`,
  `cargo clippy --all-targets -D warnings`, `cargo test` (135 pass).
- Real app (`bun run tauri dev`, WebView2 debug port): for each font and each
  theme, `CSS.getPlatformFontsForNode` on ဗုဒ္ဓ ဓမ္မ သဒ္ဓါ ကျွန်ုပ် မြှင့်
  အင်္ဂလိပ် သင်္ချိုင်း ၀–၉ reports the expected font (Pyidaungsu system /
  Noto custom / Padauk custom), with Latin on Segoe UI. Screenshots checked
  in light and dark, regular and bold, English and Burmese UI. The setting
  persists.
- Detection probe: `local(Pyidaungsu)` → true, a nonexistent font → false.

## Open

- The "(not installed)" label was not seen on screen; this machine has
  Pyidaungsu (per-user install). Only the probe was tested.
- Pyidaungsu bold reports the same family; the screenshot shows real bold
  shapes, not synthetic ones.
