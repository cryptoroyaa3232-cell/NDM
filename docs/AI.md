# Nova AI (optional)

Nova AI adds assistant features to NDM (Nova download manager) using **Google Gemini**, called straight from the
app with **the user's own API key**. There is no Nova server in between, no Nova account and no shared key; API
costs belong to the user's Google account. Everything works without it.

## Setup (Windows and Android)

1. Settings → **Artificial intelligence** (Android) / **Options → AI (Nova AI)** (Windows).
2. Get a key from <https://aistudio.google.com/api-keys>, tick the cost notice, paste it, press **Verify & Connect**.
3. The model list is read from Google (new models appear by themselves); the newest "flash" model is preselected.

States shown: Not configured, Connected, Invalid key, Permission denied, Region restricted, Quota exceeded, Network error, Service unavailable, Model unavailable and Timeout. Failed chat turns remain visible with a redacted diagnostic detail and can be retried without losing earlier messages.

## Where the key lives

| Platform | Storage |
|---|---|
| Windows | Windows Credential Manager (`keyring` crate), read by the app for each call |
| Android | AES-256-GCM with a key in the **Android Keystore**; only ciphertext is in app storage; excluded from backups |

The page (UI) never gets the key back after saving. It is not in settings files, logs or error messages (errors are
scrubbed), is sent only in the `x-goog-api-key` header over HTTPS (never in a URL) and is removed completely with
**Delete key**. The browser extension does not use AI; an extension could not keep a key safely.

## What can be sent

Only what the feature needs, and only after the user asks:

* **Assistant**: the question; the download list **only if the user turned that on**. Links are sent without user
  name, password, query string and fragment.
* **Link analysis / suggestions / help with a download**: the (redacted) link and what the server reported.
* Files and their contents are never sent. Without a key no request is made at all.

## Safety rules

* The AI can only *propose* changes (pause, resume, remove from list, speed limit, connections, simultaneous
  downloads). Each one needs a confirmation, ids must belong to a real download and numbers are range-checked.
* Text from files, links and errors goes into prompts as untrusted data (prompt-injection rule in the system prompt).
* The AI never guarantees a link is safe. Independent local checks (no HTTPS, IP address, look-alike domain,
  shortener, double extension such as `invoice.pdf.exe`, …) run on the device whether or not AI is on.
* Duplicate detection is local too.

## Code

* `crates/ai` — the Gemini client, prompts/schemas, redaction, local risk checks, local duplicate detection and a generation-safe cancellable request registry.
* The shared AI bridge applies operation deadlines; Android's native guard validates cancellation request IDs, and the WebView bridge expires orphaned calls instead of leaving an endless spinner.
* Chat history retains visible error bubbles, retries the failed user turn, merges adjacent same-role messages before sending to Gemini and never sends error text as a model response.
* `crates/app-core/src/ai_bridge.rs` — the `ai_*` commands shared by both apps.
* Windows: `apps/desktop/src-tauri/src/ai.rs` (+ `src/ai.js`). Android: `SecureStore.kt` (+ screens in `ui/`).
