> Superseded on 8 December 2026 by [production readiness](production-readiness.md), [architecture](architecture.md), and the current website source. The historical handoff below describes an earlier implementation. Current scope is US English (`en-US`), strictly local inference, no cloud rewrite, explicit model preparation, and optional history off by default. Engine selection and speed/accuracy claims require measured qualification; confidence-triggered second passes and the earlier acceptance corpus do not apply.

# VoxFlow Website Agent Handoff

Last updated: 11 September 2026

## Agent mandate

Continue the VoxFlow website from the repository at `/Users/batman/cachevector/voxflow`.

Your job is to make the public website accurately communicate the product that is already implemented: exceptionally fast, system-wide macOS dictation with Apple Speech as the primary on-device engine and local Whisper as an automatic confidence fallback. Focus changes inside `website/`. Do not redesign or modify the native app unless the product owner explicitly expands the scope.

Before editing, read this handoff, inspect the current website, and review the working-tree diff. The repository contains important uncommitted app and website work. Treat the working tree as the source of truth. Do not reset, restore, checkout, delete, or overwrite existing changes, and do not touch `.claude/`.

## Product in one sentence

VoxFlow is fast, accurate, private, system-wide dictation for Apple Silicon Macs: hold the hotkey, speak, release it, and the text appears at the cursor.

## Current product truth

### Transcription path

- The default engine preference is **Automatic**.
- Automatic mode starts with Apple's on-device `DictationTranscriber` as the fast path.
- Local Whisper `large-v3-turbo-q5_0` is retained as an automatic fallback when Apple Speech errors, times out, reports dropped audio, returns no text, or falls below the configured confidence thresholds.
- Users can select **Automatic**, **Apple**, or **Whisper** in Advanced settings.
- Apple mode disables Whisper fallback. Whisper mode bypasses Apple Speech.
- Microsoft and other cloud transcription services are not part of the transcription path.
- English locales are the initial scope, with particular support for `en-US` and `en-IN`. The system locale is matched when supported and otherwise falls back to `en-US`.

### Speed and interaction

- The listening pill appears while the hotkey is held.
- The text insertion path is deliberately decoupled from slower bookkeeping.
- As soon as paste is dispatched, the ordinary pill is hidden. Clipboard restoration, history persistence, and metrics can finish afterward without holding the animation open.
- The current owner has tested the installed build and describes it as “super instantaneous,” fast, and accurate. Do not publish this as a named testimonial without explicit permission.

The engineering targets are:

- Apple fast path key-up to insertion: p50 below 300 ms and p95 below 700 ms on the M4 reference Mac.
- Whisper fallback completion: p95 below 1.5 seconds.
- At least 20% lower relative WER than the old `small.en` baseline.
- At least 95% exact recognition for trained dictionary terms.

These remain acceptance targets, not certified marketing results. A representative Apple test and live use are working well, but the full 60-utterance benchmark corpus has not yet been run. Do not turn the target numbers into public claims until benchmark evidence exists.

### Privacy and storage

- Transcription is on-device.
- Audio is held only in memory and cleared after completion or cancellation.
- Audio is not written to disk.
- No audio or transcript telemetry is emitted.
- Transcript history is optional and local; do not say every transcript is always retained.
- Initial preparation can use the network to install an Apple language asset and download the local Whisper fallback model.

### Cleanup and cloud behavior

- Dictionary replacement, snippets, capitalization, punctuation, and mode-specific safeguards run locally first.
- Rewrite policy values are **Off**, **Adaptive**, and **Always**. The default is Adaptive.
- Adaptive mode may call Groq only for Email/Markdown output or text containing fillers, self-corrections, or repeated short spans.
- Adaptive cloud cleanup is never used in terminal or code-preservation modes.
- Groq receives text, not audio, and remains optional. Per-app cloud disabling, missing API keys, cost limits, timeout handling, and output validation are respected.
- Low speech-recognition confidence is routed to local Whisper, not to a text model.
- Avoid language implying that every transcript receives an AI or cloud rewrite.

### Requirements and preparation

- Apple Silicon Mac.
- macOS 26 or later.
- English transcription in the first release.
- Apple Speech may need to install the selected language asset.
- The local Whisper fallback model is 574,041,195 bytes, approximately 547 MiB, and is downloaded/prewarmed during onboarding.
- Existing users can continue with an older local model while the turbo fallback is prepared. Old models are not silently deleted.

## Approved messaging direction

Prefer clear product language such as:

- “Hold. Speak. Release. Your words are already there.”
- “Apple Speech for the instant fast path. Local Whisper when confidence needs a second pass.”
- “On-device transcription, with audio that never touches disk.”
- “Private by default. Optional text-only cleanup when you ask for it.”
- “Built for technical vocabulary, snippets, and system-wide use.”

Use `DictationTranscriber` when technical precision matters. In broad marketing copy, “Apple Speech” is easier to understand.

Do not claim:

- Whisper is the primary engine.
- Audio is sent to Groq or any other cloud service.
- AI cleanup always runs.
- The app makes zero network requests under all circumstances; setup assets, the fallback-model download, and update checks may use the network.
- The performance or accuracy targets have already been independently measured or guaranteed.
- Support for Intel Macs, macOS before 26, non-English languages, iOS, or Windows.

## Website issues already identified

Audit the complete site, but begin with these known inconsistencies:

1. `website/src/pages/index.astro`
   - A stage is titled “Apple Speech, on device,” while its body still says transcription runs through `whisper.cpp`. Rewrite it to describe Apple primary plus local Whisper fallback.
   - The hero implies an AI pass always transforms the transcript. Make the local-first, optional/adaptive behavior explicit.
   - The cleanup stage says every raw transcript goes through rewrite and describes it as on by default. Correct this using the policy rules above.
   - The privacy FAQ says transcription runs through Whisper. Correct the engine description while preserving the on-device promise.
   - Review old latency claims such as “pill up in 80 ms” or “text inside 1.5 s.” Remove or qualify them unless backed by current benchmark output.
   - Replace unconditional history language with “optional local history.”

2. `website/src/components/DictationTrace.astro`
   - It currently says the audio is transcribed on device by Whisper. Update the trace to show Apple Speech first and a conditional local Whisper fallback.

3. `website/src/content/docs/index.md`
   - The technology table lists only `whisper-rs` for transcription. Add the Apple primary path and distinguish the fallback.

4. Documentation under `website/src/content/docs/`
   - Keep installation, architecture, providers, performance, and troubleshooting consistent with macOS 26+, English-only initial support, the Apple asset, the 547 MiB fallback model, and optional text-only Groq cleanup.

5. Metadata and structured data
   - Review page titles, descriptions, keywords, FAQ schema, and social copy for old “Whisper-only” or “always AI rewrite” descriptions.

## Website map

- `website/src/pages/index.astro` — primary landing page, product copy, FAQ, and structured data.
- `website/src/site.ts` — canonical URL, repository/download URLs, navigation, descriptions, and keywords.
- `website/src/components/` — navigation, footer, SEO, logo, and dictation trace.
- `website/src/layouts/` — base and documentation layouts.
- `website/src/content/docs/` — public documentation.
- `website/src/styles/global.css` — global visual system.
- `website/public/` — static assets, favicon, Open Graph image, and domain configuration.
- `website/scripts/make-og.mjs` — Open Graph generation.
- `website/dist/` — generated output; do not hand-edit it.

The production site is `https://voxflow.cachevector.com`. The current Apple Silicon download URL is `https://github.com/cachevector/voxflow/releases/latest/download/VoxFlow-macos-arm64.dmg`.

The repository currently presents VoxFlow as free, open source, MIT licensed, and without a VoxFlow subscription. Preserve that position unless the product owner explicitly changes it. Optional third-party text-cleanup providers may have their own costs.

## Source-of-truth implementation files

Use these when website copy needs technical confirmation:

- `crates/voxflow-core/src/pipeline.rs` — transcription routing, confidence fallback, cleanup flow, and insertion lifecycle.
- `crates/voxflow-transcription/src/lib.rs` — shared transcription result and timing types.
- `crates/voxflow-apple-speech/` — Apple Speech bridge and on-device engine.
- `crates/voxflow-whisper/src/` — local Whisper model, preparation, and decoding.
- `crates/voxflow-config/src/lib.rs` — current settings, policies, defaults, and migration.
- `crates/voxflow-insert/src/` — paste dispatch and clipboard restoration behavior.
- `src/settings/pages/Transcription.tsx` — user-facing engine and locale controls.
- `src/settings/pages/AIRewrite.tsx` — rewrite policy controls.
- `docs/speech-benchmark.md` — benchmark procedure and the distinction between targets and measured results.
- `README.md` and `docs/macos-setup.md` — installation and system requirements.

## Repository state and safety

- Branch: `master`.
- Starting base commit for the current implementation: `15f58ad`.
- Remote: `https://github.com/cachevector/voxflow.git`.
- The complete local-transcription implementation is currently uncommitted and spans Rust, Swift, Tauri, settings, docs, and website files.
- Several website files already contain relevant edits. Read their diffs before changing them and build on top of those edits.
- Do not perform broad formatting, dependency upgrades, generated-file churn, or app refactors as part of the website task.
- Do not use destructive Git commands. Do not discard changes that appear unrelated.

Start with:

```bash
cd /Users/batman/cachevector/voxflow
git status --short
git diff -- website README.md docs/macos-setup.md docs/speech-benchmark.md

# The website has its own lockfile but sits beside a separate pnpm workspace.
# Install from this directory with workspace discovery disabled.
cd website
pnpm install --frozen-lockfile --ignore-workspace
```

## Suggested website scope

1. Audit all public copy for product accuracy.
2. Establish a concise hierarchy around speed, accuracy, privacy, and developer workflows.
3. Explain the two-engine architecture without making the landing page feel technical or complicated.
4. Make cloud behavior unmistakable: transcription stays local; optional cleanup can send eligible text.
5. Refresh the interaction demo so the pill disappears when insertion occurs and any fallback appears conditional.
6. Align documentation, metadata, FAQ schema, installation requirements, and download calls to action.
7. Preserve or improve accessibility, responsive behavior, reduced-motion handling, SEO, and page performance.
8. Keep claims evidence-based. If a claim depends on missing benchmark data or a product decision, flag it instead of inventing it.

Do not make the site visually generic. The existing terminal/developer character is valuable, but the finished page should sell the experience first and reveal engine details progressively.

## Acceptance checklist

- [ ] No public page describes Whisper as the default/only transcription engine.
- [ ] No public page implies audio is uploaded or stored on disk.
- [ ] Optional text-only cloud cleanup is clearly separated from transcription.
- [ ] Automatic, Apple, and Whisper modes are described consistently where relevant.
- [ ] macOS 26+, Apple Silicon, English scope, and onboarding downloads are accurate.
- [ ] The interaction demo ends its transcribing state at text insertion.
- [ ] Benchmark targets are not presented as achieved measurements.
- [ ] Pricing and open-source language remains consistent across the landing page, docs, metadata, and FAQ.
- [ ] No existing uncommitted app work is lost.
- [ ] Website checks and production build pass.

Run before handoff:

```bash
cd /Users/batman/cachevector/voxflow/website
pnpm check
pnpm build

cd /Users/batman/cachevector/voxflow
git diff --check
git status --short
```

Baseline on 11 September 2026: `pnpm check` completed with zero errors, warnings, or hints, and `pnpm build` successfully generated all 10 static pages and the Open Graph image.

In the final report, list the copy and visual changes made, any claims deliberately withheld for lack of evidence, the verification results, and any product-owner decisions still needed.
