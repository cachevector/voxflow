---
title: Install on macOS
description: Download the VoxFlow DMG, drag it into Applications, and start dictating.
group: Start here
order: 2
sidebarLabel: Install
---

The next production release requires a Developer ID-signed, notarized, stapled DMG. Qualification is still in progress; older release binaries do not contain all changes described here.

Requirements: macOS 26+, Apple Silicon, minimum M1/8 GB. Install from a qualified release by opening the DMG and dragging VoxFlow to Applications.

Setup shows actual microphone and Accessibility permissions, explicitly installs the local model, and requires a successful practice dictation. No provider key is needed.

For development: run `pnpm install --frozen-lockfile` and `pnpm tauri dev` with Rust, Xcode/Swift 6.2+, CMake, Node.js, and pnpm 9 installed.
