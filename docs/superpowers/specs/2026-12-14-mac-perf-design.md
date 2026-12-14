# Mac performance pass

**Why:** the Mac build is the newest platform and just had Dock bugs; the app's promise is "light".
**Goal:** measure what a user feels on macOS (time to first frame, RAM idle / playing, CPU with the window hidden or idle) and fix what the numbers clearly point at, with before/after figures.
**Non-goals:** new features; changes that only show in micro-benchmarks; anything Windows/Android-specific.
**Anti-goals:** a regression on other platforms; a faster app that plays worse.
**Approaches:** (1) measure, then fix the top items (picked); (2) blind review of hot paths: rejected, no evidence.
**Constraints:** work on branch `mac-perf` in a separate worktree; nothing released without the owner's yes.

## Findings (2026-12-14, MacBook Retina, 1280×800 window, 2 runs each)

| | OpenGL (before) | Metal (after) |
|---|---|---|
| Memory, idle | ~148 MB | ~112 MB |
| Memory, playing | ~194 MB | ~167 MB |
| Memory, window hidden | ~134 MB | ~85 MB |
| CPU idle / playing / hidden | 0.2 / 2.2 / 1.2 % | 0.2 / 2.7 / 1.2 % |

- With OpenGL, AppKit keeps 3 extra window-sized surfaces (15.6 MB each on Retina) on top of OpenGL's 2. Metal draws straight into the layer.
- The rest of the playing-vs-paused gap is GPU memory from redrawing (beat-nodding logo at 30 fps, mascot at 10 fps): deliberate, left alone.
- Heap is small (~20 MB live). CPU already low.
- Cost: +3 MB per architecture in the binary (wgpu). If Metal fails to start, the window opens with OpenGL; `GENGFI_RENDERER=glow` forces it.
