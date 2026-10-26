# Spike: GitHub Copilot CLI as a provider (2026-10-26)

Copilot CLI 1.0.80, model `claude-sonnet-5`, transcribe prompt v1 with the
schema appended (Copilot has no `--json-schema`). Script:
the session scratchpad `copilot-spike.ts` (one page, prints CER).

## Least privilege

- `--available-tools=` (empty) does **not** remove tools. With it, Copilot
  listed the folder, read a canary file and ran `echo PWNED` in PowerShell
  without asking. Never use it.
- `--available-tools=akkhara_no_tools` (an allowlist naming a tool that does
  not exist) works: no `tool.execution_*` events in 4 runs, including one that
  asked for tools on purpose.
- Copilot loads user-level plugins, skills and agent hooks (here a Windows
  Terminal marketplace) from `~/.copilot`. A fresh `COPILOT_HOME` per run
  avoids them; sign-in still works (keyring). Copilot writes session state
  (transcript, `session-store.db`) into that home, so it must be deleted with
  the run.
- Also used: `--disable-builtin-mcps --no-custom-instructions
  --disallow-temp-dir --no-auto-update --log-level none`, cwd = a temp folder
  holding only the page image, image via `--attachment`.

## Output

`--output-format json` gives JSONL events; the answer is the last
`assistant.message` content. It came wrapped in a ```json fence on every
page, so the parser must strip a fence. Regions were present on every block.

## Accuracy (single runs, grapheme CER)

| Page | Copilot Sonnet 5 | Claude Code Sonnet (Phase 0) | Claude Code Opus |
|---|---|---|---|
| 01-clean-language | 0.00% | 0.0% | 0.0% |
| 09-pali-itipiso | 3.42% | 5.1% | 0.0% |
| 29-real-handwriting-2 | 26.37% | 23.1% | 7.7% |

17–32 s per page. (The Claude Code columns used Sonnet 5.5, not the same
model; see below.)

## Full test set (29 ready pages, `--tag copilot-sonnet5`)

Adapter: `runCopilot` in `spike/scripts/providers.ts` (same flags as above).
29/29 pages, 0 failed, 0 needs review, 0 tool calls, median 14.4 s.

| Config | CER | Handwriting |
|---|---|---|
| Copilot `claude-sonnet-5` | 5.9% | 34.5% |
| Claude Code `sonnet` (= `claude-sonnet-5-5`) | 3.5% | 25.0% |
| Claude Code `opus` (= `claude-opus-5-5`) | 1.6% | 13.4% |

Not a fair comparison: Phase 0's `sonnet` was Sonnet 5.5 (model id in the raw
output), while this run used the older Sonnet 5. Errors are fine-detail
misreadings, most often the ဂ under a kinzi dropped (မင်္ဂလ → မင်္လ), on
small images too, so the model is the likelier cause than resizing.

## Cancel

`bun spike/scripts/cancel-test.ts copilot 6`: returned 0.3 s after cancel,
error `cancel`, no partial text, no leaked `copilot.exe`, run folder and
COPILOT_HOME both removed.

## Like-for-like rerun (same models as Claude Code)

| Config | All 29 pages | Handwriting (2) | Median time |
|---|---|---|---|
| Copilot `claude-sonnet-5.5` | 3.7% | 27.3% | 11.6 s |
| Claude Code `sonnet` (Sonnet 5.5) | 3.5% | 25.0% | 8.7 s |
| Copilot `claude-opus-5.5` (handwriting only) | – | 21.9% | 55.3 s |
| Claude Code `opus` (Opus 5.5) | 1.6% | 13.4% | 14.8 s |

0 failed, 0 needs review, 0 tool calls in every run. With the same model,
Copilot matches Claude Code on print (difference within run-to-run noise).
Opus via Copilot: page 28 27.8% vs 27.0%, page 29 19.4% vs 7.7%; two pages,
one run each, so not conclusive, and about 4x slower.

## Verdict

Viable as a third provider with the flags above. Build it the same way as the
Claude Code adapter; default model `claude-sonnet-5.5`.

## Open

- Premium-request multipliers per model on the user's plan.
- Opus 5.5 via Copilot on more handwriting before recommending it there.

## Built into the app (2026-10-26)

`src-tauri/src/providers/copilot.rs`. Differences from the spike adapter:
the prompt goes on **stdin** (no `-p`), so long text-only prompts (repair up
to 200 KB, translation) are not limited by the Windows command line;
`COPILOT_ALLOW_ALL` and `COPILOT_CUSTOM_INSTRUCTIONS_DIRS` are removed from
the environment; the Copilot home is an `akkhara-run-*` dir, so the startup
sweep removes one left by a crash. Models offered: `claude-sonnet-5.5`
(default) and `claude-opus-5.5`, the two that were measured. Claude Haiku 5.5
currently fails through Copilot (`thinking.type.enabled` 400).

Verified: 6 unit tests; `cargo test --test live live_copilot -- --ignored`
(found Copilot 1.0.103 via WinGet, 2 pages OCR, one text-only repair call,
no temp dirs left).
