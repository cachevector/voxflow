# Production release

Production releases are blocked until the exact candidate commit has reviewed evidence meeting `scripts/verify-readiness.py`. `release/readiness.json` is intentionally incomplete; never fill it with estimates or synthetic results.

Use `scripts/select-engine.py` with the reviewed candidate summaries to select a default. Its output becomes `release/engine.json`; commit that selection before qualifying the exact release commit. The verifier checks that the compiled engine selection matches the report.

Collect reports on M1/8 GB and M4, macOS 26 and the current supported version, built-in/USB/Bluetooth microphones, and the documented app matrix. Complete the 1,000-session soak and seven-day daily-use run. Evidence identifies the exact clean source commit. Store the completed report externally so adding it does not change the commit being qualified.

Required signing credentials: a Developer ID Application certificate, its private key, and Apple notarization credentials. An Apple Development identity or ad-hoc signature is insufficient. Keep the existing bundle identifier to preserve permissions across signed upgrades. Never commit private credentials.

For local production packaging, supply `APPLE_SIGNING_IDENTITY` and either `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` or the supported App Store Connect API-key environment variables. Set `READINESS_REPORT_PATH` to the reviewed external JSON report before packaging; the script's default template blocks unqualified builds. Local development continues to use `pnpm tauri build` without claiming production qualification.

The GitHub Release workflow requires the reviewed readiness JSON on manual dispatch, verifies the exact candidate commit, imports the distribution certificate, and builds an arm64 app and DMG as a **draft release**. Tag-only runs have no evidence and fail closed. Configure the documented signing/notarization secrets in the repository before use.

Before promoting a draft, verify signatures, Gatekeeper acceptance, notarization tickets/stapling, fresh install, upgrade from an existing installation, permission continuity, and fully offline dictation after setup. Test the actual downloaded DMG, not only the development app. Retain the previous signed installer and verify settings/history compatibility before offering rollback. Updates are manual; VoxFlow performs no background update checks.
