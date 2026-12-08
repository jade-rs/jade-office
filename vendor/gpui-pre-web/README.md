# gpui-pre-web 0.3.16 local patch

Source: crates.io `gpui-pre-web` 0.3.16, Zed revision
`344bcda06a42124147911e689684d48a8853ef6b`. Apache-2.0; see LICENSE-APACHE.

This copy fixes browser IME candidate positioning. Upstream leaves
`PlatformWindow::update_ime_position` empty and the hidden textarea at (0, 0).

Local IME changes in `src/ime_mirror.rs`, `src/window.rs` and `src/events.rs`:

- Position the textarea at the input handler's candidate bounds in CSS pixels.
- Measure and scroll its native caret to that position despite mirrored context.
- Refresh after drawing, including scrolling, zooming and active composition.
- Preserve the textarea's value, selection and focus while positioning it.

Local clipboard changes in `src/platform.rs` and `src/events.rs` preserve HTML clipboard data and fall back to plain text when needed. `Cargo.toml` enables `BlobPropertyBag` for these writes.

The normalized registry Cargo.toml is included to build outside Zed's workspace.
Remove the patch in crates/jade-gpui-web/Cargo.toml when an upstream release
provides this behavior.
