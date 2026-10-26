# Phase 0 results

Grapheme CER (UAX #29 clusters, NFC). **CER** ignores whitespace; **CER+ws** collapses whitespace runs to one space and counts it. Failed runs count as empty output. Aggregates are total edits / total reference graphemes.

## Overall

| Config | Pages | Failed | Needs review | Tool calls | CER | CER+ws | Median time |
|---|---|---|---|---|---|---|---|
| `claude-opus` (claude opus) | 29 | 0 | 0 | 0 | **1.6%** | 1.7% | 14.8s |
| `claude-sonnet` (claude sonnet) | 29 | 0 | 0 | 0 | **3.5%** | 3.3% | 8.7s |
| `claude-sonnet-enhance` (claude sonnet prep=enhance) | 29 | 0 | 0 | 0 | **2.5%** | 2.5% | 9.7s |
| `codex-luna` (codex gpt-6-luna) | 27 | 0 | 0 | 0 | **27.4%** | 24.2% | 14.9s |
| `codex-luna-enhance` (codex gpt-6-luna prep=enhance) | 27 | 0 | 0 | 0 | **18.0%** | 15.7% | 14.9s |
| `codex-luna-high` (codex gpt-6-luna high) | 27 | 0 | 0 | 0 | **22.6%** | 20.6% | 26.8s |
| `copilot-opus55` (copilot claude-opus-5.5) | 2 | 0 | 0 | 0 | **21.9%** | 20.4% | 55.3s |
| `copilot-sonnet5` (copilot claude-sonnet-5) | 29 | 0 | 0 | 0 | **5.9%** | 5.5% | 14.4s |
| `copilot-sonnet55` (copilot claude-sonnet-5.5) | 29 | 0 | 0 | 0 | **3.7%** | 3.5% | 11.6s |
| `tesseract` (tesseract) | 29 | 0 | 0 | 0 | **49.1%** | 49.9% | 1.1s |
| `tesseract-enhance` (tesseract prep=enhance) | 27 | 0 | 0 | 0 | **66.6%** | 65.4% | 1.0s |

## CER by category

| Config | clean_print | pali | mixed | screenshot | form | old_print_sim | sign | handwriting |
|---|---|---|---|---|---|---|---|---|
| `claude-opus` | 0.1% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 13.4% |
| `claude-sonnet` | 0.7% | 2.5% | 0.0% | 0.0% | 0.0% | 0.3% | 0.0% | 25.0% |
| `claude-sonnet-enhance` | 0.3% | 0.7% | 0.0% | 0.0% | 0.0% | 0.0% | 1.4% | 19.8% |
| `codex-luna` | 24.1% | 43.4% | 11.3% | 28.9% | 16.6% | 49.0% | 11.3% | – |
| `codex-luna-enhance` | 8.0% | 45.7% | 8.5% | 4.2% | 17.1% | 41.5% | 14.1% | – |
| `codex-luna-high` | 12.6% | 37.7% | 6.9% | 38.4% | 17.1% | 47.3% | 8.5% | – |
| `copilot-opus55` | – | – | – | – | – | – | – | 21.9% |
| `copilot-sonnet5` | 1.1% | 4.8% | 0.6% | 2.1% | 1.6% | 4.3% | 2.8% | 34.5% |
| `copilot-sonnet55` | 0.4% | 2.3% | 0.0% | 0.0% | 0.0% | 0.3% | 2.8% | 27.3% |
| `tesseract` | 54.4% | 47.8% | 19.4% | 44.0% | 50.3% | 52.1% | 39.4% | 79.4% |
| `tesseract-enhance` | 85.0% | 69.7% | 35.6% | 58.9% | 85.5% | 61.3% | 22.5% | – |

## CER by page

| Page | `claude-opus` | `claude-sonnet` | `claude-sonnet-enhance` | `codex-luna` | `codex-luna-enhance` | `codex-luna-high` | `copilot-opus55` | `copilot-sonnet5` | `copilot-sonnet55` | `tesseract` | `tesseract-enhance` |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 01-clean-language (clean_print) | 0.0% | 0.6% | 0.0% | 15.5% | 6.6% | 6.6% |  | 0.0% | 0.0% | 49.7% | 87.8% |
| 02-clean-weather (clean_print) | 0.0% | 1.2% | 0.0% | 8.6% | 8.6% | 12.3% |  | 0.6% | 0.0% | 63.6% | 87.0% |
| 03-clean-school (clean_print) | 0.0% | 0.6% | 0.0% | 18.2% | 2.2% | 21.5% |  | 0.0% | 0.6% | 56.4% | 92.3% |
| 04-clean-farming (clean_print) | 0.0% | 1.8% | 0.6% | 35.5% | 6.0% | 3.6% |  | 3.6% | 1.8% | 30.7% | 96.4% |
| 05-clean-story (clean_print) | 0.5% | 0.0% | 0.0% | 51.6% | 17.2% | 27.4% |  | 2.2% | 0.0% | 70.4% | 84.9% |
| 06-clean-health (clean_print) | 0.0% | 0.0% | 1.4% | 10.7% | 6.4% | 0.0% |  | 0.0% | 0.0% | 54.3% | 56.4% |
| 07-pali-namo (pali) | 0.0% | 3.9% | 0.0% | 0.0% | 91.2% | 6.9% |  | 3.9% | 2.0% | 59.8% | 61.8% |
| 08-pali-mangala (pali) | 0.0% | 1.0% | 3.1% | 71.1% | 59.8% | 42.3% |  | 10.3% | 4.1% | 56.7% | 61.9% |
| 09-pali-itipiso (pali) | 0.0% | 5.1% | 0.0% | 63.2% | 9.4% | 68.4% |  | 1.7% | 3.4% | 53.0% | 71.8% |
| 10-pali-nissaya (pali) | 0.0% | 0.0% | 0.0% | 38.7% | 31.1% | 30.3% |  | 4.2% | 0.0% | 25.2% | 80.7% |
| 11-mixed-unicode (mixed) | 0.0% | 0.0% | 0.0% | 1.9% | 6.2% | 1.9% |  | 0.0% | 0.0% | 9.3% | 50.0% |
| 12-mixed-meeting (mixed) | 0.0% | 0.0% | 0.0% | 17.5% | 11.7% | 6.7% |  | 0.0% | 0.0% | 18.3% | 37.5% |
| 13-mixed-vocab (mixed) | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |  | 2.1% | 0.0% | 8.2% | 18.6% |
| 14-mixed-tech (mixed) | 0.0% | 0.0% | 0.0% | 24.8% | 14.2% | 17.7% |  | 0.7% | 0.0% | 39.7% | 29.1% |
| 15-screen-chat (screenshot) | 0.0% | 0.0% | 0.0% | 34.1% | 10.6% | 43.5% |  | 2.4% | 0.0% | 70.6% | 80.0% |
| 16-screen-settings (screenshot) | 0.0% | 0.0% | 0.0% | 16.7% | 1.5% | 13.6% |  | 0.0% | 0.0% | 89.4% | 80.3% |
| 17-screen-post (screenshot) | 0.0% | 0.0% | 0.0% | 43.0% | 3.1% | 57.8% |  | 3.9% | 0.0% | 3.9% | 41.4% |
| 18-screen-error (screenshot) | 0.0% | 0.0% | 0.0% | 3.5% | 0.0% | 15.8% |  | 0.0% | 0.0% | 42.1% | 42.1% |
| 19-form-personal (form) | 0.0% | 0.0% | 0.0% | 22.4% | 24.1% | 19.0% |  | 0.9% | 0.0% | 73.3% | 75.9% |
| 20-form-prices (form) | 0.0% | 0.0% | 0.0% | 7.8% | 6.5% | 14.3% |  | 2.6% | 0.0% | 15.6% | 100.0% |
| 21-oldsim-preface (old_print_sim) | 0.0% | 0.0% | 0.0% | 41.3% | 41.3% | 50.0% |  | 0.0% | 0.0% | 31.5% | 56.5% |
| 22-oldsim-king (old_print_sim) | 0.0% | 0.0% | 0.0% | 20.8% | 11.5% | 11.5% |  | 0.0% | 0.0% | 47.9% | 100.0% |
| 23-oldsim-bagan (old_print_sim) | 0.0% | 0.0% | 0.0% | 71.4% | 55.2% | 100.0% |  | 8.6% | 0.0% | 51.4% | 46.7% |
| 24-oldsim-metta (old_print_sim) | 0.0% | 1.8% | 0.0% | 67.9% | 67.9% | 5.4% |  | 10.7% | 1.8% | 94.6% | 30.4% |
| 25-sign-nosmoking (sign) | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |  | 0.0% | 0.0% | 100.0% | 33.3% |
| 26-sign-street (sign) | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |  | 0.0% | 0.0% | 31.0% | 31.0% |
| 27-sign-shop (sign) | 0.0% | 0.0% | 4.2% | 33.3% | 41.7% | 25.0% |  | 8.3% | 8.3% | 4.2% | 4.2% |
| 28-real-handwriting-1 (handwriting) | 27.0% | 29.6% | 36.5% |  |  |  | 27.8% | 50.4% | 27.0% | 100.0% |  |
| 29-real-handwriting-2 (handwriting) | 7.7% | 23.1% | 12.8% |  |  |  | 19.4% | 27.8% | 27.5% | 70.7% |  |
