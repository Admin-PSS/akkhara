# Phase 3 — Translate and analyze

Date: 2026-10-26. Status: **done**, with the open items listed below.

SPEC §10 scope: Stages E (translate) and F (analyze), glossary, and chat over
the document.

## What was done

### Stage E — translation (`translate.rs`, `prompts/translate/v1*`)

- Two directions (my→en, en→my) and three registers (formal, literary,
  plain).
- Pali handling: keep the term with a gloss (default, per SPEC for Buddhist
  texts), or translate it.
- The project glossary is sent with every request.
- **Block-aligned.** Each translated block keeps its source block's id, so
  the UI shows source and translation as pairs. Exports can contain the
  transcript, the translation, or both (parallel text).
- **Chunked:** at most 6000 characters or 40 blocks per request. Two
  neighbouring blocks on each side go along, marked CONTEXT, and must not be
  translated.
- **Checkpointed.** A failed chunk leaves its blocks in `missing` while the
  finished ones are saved, and the run is marked failed with "press Retry".
  Retry (or Translate again) re-sends only the missing blocks when the source
  text is unchanged. **Cancel writes nothing** (SPEC §11).
- Strict parsing: only the requested ids are accepted, and extras are ignored.
  Burmese output goes through the full normalizer, so a Zawgyi answer is
  converted.
- Translations live in their own table (schema v3), not in the transcript
  history. Every run or edit is a new row, and editing a translation in the
  UI saves an `edited` row.

### Stage F — analysis (`analyze.rs`, `prompts/analyze/v1*`)

- Tasks: summarize, explain the selected paragraph, ask (chat with recent
  history), find key terms, and gloss Pali terms.
- The scope is this page, the selected pages or all pages, capped at 150,000
  characters (clear message beyond that).
- Every answer cites refs `p{page}:{block}`. Refs are resolved to page and
  block ids, and refs that do not exist are dropped and recorded. Inline
  `[p3:b2]` and `[p3:b2, p3:b4]` markers become clickable chips; a click
  jumps to the page, selects the block, shows its region on the image and
  flashes it.
- A question typed in Burmese is answered in Burmese; otherwise answers use
  the UI language.
- Chats are stored per project (`chats`, `chat_messages`, schema v3).
  Errors are posted into the chat. Terms from the glossary and Pali tasks
  have **Add to glossary** buttons.

### Glossary

- A dialog with inline edit, add and delete. Adding an existing term updates
  it.
- Entries are used by translation and analysis prompts.

### Other

- **PDFium is bound once per process.** Concurrent PDF imports, and the two
  PDF tests running in parallel, failed before. Found by the test suite and
  fixed with a shared instance and a concurrency test.
- Schema v3, migrated in place. The real library from Phase 2 went v2 → v3
  with 7 pages intact.
- Export dialog: content (transcript / translation / both); "both" works in
  `.txt` and `.docx`.

## How it was verified

- `cargo fmt --check`, `cargo clippy --all-targets -D warnings` and
  `cargo test`: **104** unit tests. New ones cover:
  - chunking limits and context marking;
  - parse rejects unknown fields and extra ids;
  - a failed chunk is checkpointed and Retry sends only the gap;
  - cancel discards;
  - Zawgyi in en→my output is converted;
  - citation resolution and bogus-ref dropping;
  - bounded chat history;
  - translation and analysis runs through the real job queue;
  - glossary upsert;
  - content export, including a parallel text;
  - translation edits fill missing blocks;
  - migration to v3;
  - shared PDFium.
- `bun run check` and `bun test`: 24 tests, and the catalog parity test
  passes with the new keys.
- Live CLI (`cargo test --test live -- --ignored`, Sonnet):
  - **my→en, literary (Pali page):** every block was translated, and Pali
    epithets were kept with glosses ("an arahant (a worthy one, free from
    defilements) … knower of the worlds (lokavidū)"). The glossary rendering
    "the Blessed One" was used.
  - **my→en, plain (weather):** natural English, with nothing missing.
  - **en→my, formal:** clean Myanmar Unicode that the normalizer leaves
    unchanged and the detector does not flag as Zawgyi.
  - **Analysis:**
    - The summary cites every block it uses, with 0 invented refs.
    - "What does the weather report expect for coastal areas?" cited exactly
      `p2:b3`.
    - The Pali task listed the Iti pi so epithets with correct glosses and
      refs, and said the prose pages have no Pali.
- Real app, driven over WebView2's debug port:
  - added a glossary entry through the dialog;
  - translated a page from the Translation tab (the glossary term was used);
  - Summarize from the Analyze drawer;
  - a Burmese question about a topic not in the project got an honest "the
    document does not say";
  - a Burmese question about Zawgyi got a correct Burmese answer citing
    `p5:b3`;
  - clicking citation `p5:b2` jumped to page 5 and block b2, with its region
    shown on the image;
  - parallel-text `.txt` and `.docx` exported;
  - screenshots checked in light and dark themes, in English and Burmese;
  - originals byte-identical, and no `akkhara-run-*` temp dirs left.
- Bugs found and fixed in that session:
  - Grouped citations `[a, b]` were not clickable.
  - The analysis drawer covered the text pane, so a jump was invisible; the
    workspace now makes room for the drawer.
  - Burmese questions were answered in English.

## Not measured

- **Translation quality has no metric.** There is no reference translation
  set; the numbers above are property checks (complete, aligned, clean
  Unicode, glossary used) plus my reading of the outputs. A small human
  reference set would make register and glossary changes measurable.

## Open

- A reference translation set (Burmese and English) to measure changes, and
  ideally a native reviewer for the en→my output.
- At ~1300 px window width, with the analysis drawer open, the workspace
  header wraps to two lines. It works, but it is cramped; a narrower drawer
  or collapsible page strip would help.
- Analysis of very long documents (> 150,000 characters) needs per-page
  summaries first, or retrieval. For now the user narrows the page scope.
- Still open from earlier phases: real handwriting, Zawgyi-era and long
  scans for the test set; PDFium hashes for macOS/Linux; CER inside the dev
  build (SPEC §11).
