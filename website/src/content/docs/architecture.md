---
title: Architecture
description: How the VoxFlow Rust workspace is laid out — the crates, the pipeline they form, and how the Tauri shell sits on top of them.
group: Under the hood
order: 8
---

The Rust/Tauri app captures microphone audio, detaches recordings into a bounded FIFO worker, recognizes speech through a shared local engine interface, applies vocabulary corrections, and checks focus before paste dispatch.

Recording can continue while an earlier utterance is processed. Raw audio stays in memory; trimming affects an inference copy. Native Swift code handles Apple audio conversion, focus snapshots, and asynchronous rich-clipboard restoration.

The default build has no cloud-inference client. Performance and accuracy qualification remain release gates.
