# Ubuntu 22.04 development verification — 2026-12-24

Status: **development verification, not an accepted Linux release**. Windows preview v0.99 source checkpoint: `fb52271d70dcc4d7275c76cb772867fa5bf9e6bf`.

## Verified results

- Ubuntu 22.04.5 LTS in VMware; WebKitGTK 4.1 2.50.4, Wayland, VMware SVGA II / vmwgfx. Frontend build and native Rust check/build passed.
- Base native dev build: 1m 44s, 44 compiler warnings, no errors. Experimental dialog-warmup candidate also compiled on Ubuntu (18.13s dev; 6m 02s optimized release; 44 warnings). The optimized executable has not yet been launched, packaged or accepted.
- Native GUI: Wayland default renderer drew corrupted regions; `WEBKIT_DISABLE_DMABUF_RENDERER=1` restored correct visible layout but first-open UI lag remained. Forced SHM caused corruption. Per-process X11 + DMABUF-disabled also lagged; X11 without that workaround produced a blank window. These are observations in one VM, not a general Linux limitation or final renderer fix.
- Experimental candidate preloads Settings and Session Log modules in staged idle callbacks, only in Linux software compatibility mode. Five targeted Node unit tests passed on the development host. No dialog mounting, credential/log access, native requests or automatic connection during preload. First-click stutter persisted in actual Ubuntu testing; no demonstrated speedup. Candidate source is retained separately on branch `experiment/ubuntu-dialog-warmup`, not merged into main.

## Warm resource sample

20-second, 40-sample process-tree capture in an already-running test app: VM RAM 7.7 GiB, available 6.1 GiB, swap used 0; summed process RSS 451–455 MiB (shared pages counted more than once); top CPU sum average 17%, peak 48%, ten idle samples 0%. This is not whole-machine CPU utilization, PSS, cold-start timing, or evidence of universal performance. No shortage was apparent in this warm sample.

## Remaining acceptance

Use an isolated test data directory and the known-good process-local renderer flag for actual optimized executable cold/warm comparison; measure click-to-visible latency and CPU/RSS before making further UI changes. Ordinary SSH/SFTP storage and transfer, security-store behavior, real Serial hardware, macOS, installers and full product release remain unverified or gated. No production data or real external hosts were tested. Do not treat source preview or a successful build as a release.
