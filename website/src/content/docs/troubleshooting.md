---
title: Troubleshooting
description: Fixes for the failures people actually hit — a dead hotkey, silent recordings, text that never arrives, and slow transcription.
group: Under the hood
order: 10
---

If no signal arrives, verify the selected input device and microphone permission. Bluetooth microphones may need time to switch profiles. An interrupted or incomplete recording should be retried rather than trusted as a complete transcript.

If focus changed, recover the result from History → latest result and copy it manually. Failed-recording audio is retained only in memory for up to five minutes for explicit retry. Dismissal or app exit removes recovery state.

Model installation failures remain visible and can be retried. No model download starts on hotkey release. Diagnostics are local and exclude audio, transcripts, credentials, and field contents; review before sharing.
