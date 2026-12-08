---
title: Offline operation
description: Install local speech models and understand offline operation.
group: Using VoxFlow
order: 5
---

VoxFlow no longer accepts cloud provider keys or sends audio or transcripts to remote inference services. Install the speech model explicitly during setup, then dictate offline. Existing Keychain items from older versions are left untouched.

The evaluation build supports Apple Speech and installed Whisper. WhisperKit is an optional developer benchmark backend. A production engine will be chosen from measured accuracy, latency, and memory results.
