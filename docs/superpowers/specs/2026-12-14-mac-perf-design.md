# Mac performance pass

**Why:** the Mac build is the newest platform and just had Dock bugs; the app's promise is "light".
**Goal:** measure what a user feels on macOS (time to first frame, RAM idle / playing, CPU with the window hidden or idle) and fix what the numbers clearly point at, with before/after figures.
**Non-goals:** new features; changes that only show in micro-benchmarks; anything Windows/Android-specific.
**Anti-goals:** a regression on other platforms; a faster app that plays worse.
**Approaches:** (1) measure, then fix the top items (picked); (2) blind review of hot paths: rejected, no evidence.
**Constraints:** work on branch `mac-perf` in a separate worktree; nothing released without the owner's yes.
