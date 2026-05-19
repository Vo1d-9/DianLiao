# Goal Chat Agent

Windows-first Tauri desktop assistant that captures the active chat window on demand, merges short-term session memory, and generates goal-oriented reply suggestions with an LLM.

## What is implemented

- Tauri desktop app skeleton with a static front-end UI
- Structured goal card editor
- Active window detection on Windows
- Native Windows UIAutomation capture path with PowerShell UIAutomation fallback
- Bubble-level OCR fallback with optional RapidOCR provider and Windows OCR fallback
- OCR fallback interface stub
- Session memory persisted locally as JSON
- Goal-aware LLM generation and rewrite pipeline
- Mock generation path when `LLM_API_KEY` is not configured

## Project layout

- `src/`: static front-end UI
- `src-tauri/`: Rust backend and Tauri configuration
- `scripts/`: Windows capture scripts

## Environment

Install these locally before running:

1. Node.js 18+
2. Rust toolchain with `cargo` and `rustc`
3. Tauri prerequisites for Windows

## Run

```powershell
npm install
npm run tauri dev
```

Optional environment variables for a real OpenAI-compatible LLM backend:

```powershell
$env:LLM_API_KEY="..."
$env:LLM_API_BASE="https://api.openai.com/v1/chat/completions"
$env:LLM_MODEL="gpt-4o-mini"
```

Anthropic Messages-compatible backends are also supported. If `LLM_API_KEY` is not set, the app will automatically use these variables:

```powershell
$env:ANTHROPIC_API_KEY="..."
$env:ANTHROPIC_BASE_URL="https://api.anthropic.com"
$env:ANTHROPIC_MODEL="claude-3-5-sonnet-latest"
```

`ANTHROPIC_BASE_URL` can be either the service root, a `/v1` URL, or a full `/v1/messages` URL. If no model API key is set, the app uses local fallback replies so the capture and UI pipeline can still be exercised.

Optional OCR provider:

```powershell
pip install rapidocr_onnxruntime
```

If RapidOCR is not available, the OCR fallback automatically uses Windows OCR.

## Current limitations

- Windows only
- Native accessibility capture depends on the target chat app exposing readable UIAutomation or legacy accessibility text
- OCR fallback is only scaffolded, not yet wired to a real OCR engine
- Global floating button and tray residency are not implemented yet; current build exposes the main assistant window
