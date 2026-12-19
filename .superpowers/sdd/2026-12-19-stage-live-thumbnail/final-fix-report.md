# Final fix report

- Refresh deadlines are cleared when Stage Manager is disabled or no monitor is available, without creating output state.
- Stable Stage Manager quad IDs now retain only current/previous render generations, matching part-texture retention. Undrawn cards can receive a new ID after two frames; this may cause one full-card damage on reappearance.
- Added quad retention unit coverage and the requested pre-migration specification note.

## Verification

- `cargo test -p clarion --lib stage_manager` — 62 passed.
- `cargo test -p clarion --lib stage_manager_render` — 25 passed.
- Output contains only the known `src/tests/privacy.rs` `noop_method_call` warning.

The disabled-rail regression now uses the production configuration path: it mutates
`config.overview.stage_manager.on`, calls `Layout::update_config(&config)`, plans
once through the disabled early return, and advances four texture intervals. The
test first advances one interval and asserts the open rail pulse is armed.
