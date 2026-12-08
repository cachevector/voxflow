---
title: Performance budget
description: The latency and resource targets VoxFlow is built against, and how they are measured.
group: Under the hood
order: 9
---

Performance targets are release gates, not current measurements. Warm short dictation must achieve p50 release-to-paste at most 500 ms and p95 at most one second on M4; M1/8 GB p95 must be at most 1.5 seconds.

Capture startup, recognition, paste dispatch, clipboard restoration, and readiness are measured separately. Clipboard restoration is asynchronous. Bluetooth inputs may initially deliver digital silence. File inference benchmarks do not measure live release-to-paste latency.

The next release still needs real US English, hardware, idle-recovery, and seven-day daily-use validation.
