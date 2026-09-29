//! Native application-quit protection for editor drafts held in the webview.
//! Window-close events alone do not cover macOS Quit / Cmd+Q.
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::State;

#[derive(Default)]
struct DraftState {
    generation: u64,
    sequence: u64,
    dirty: bool,
    confirmed: bool,
}

#[derive(Default)]
pub struct EditorLifecycle(Mutex<DraftState>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    generation: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirtyRequest {
    generation: u64,
    sequence: u64,
    dirty: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmRequest {
    generation: u64,
    sequence: u64,
}

impl EditorLifecycle {
    fn register(&self) -> Result<Registration, String> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| "Editor close protection is unavailable")?;
        state.generation = state
            .generation
            .checked_add(1)
            .ok_or("Editor lifecycle exhausted")?;
        state.sequence = 0;
        state.confirmed = false;
        // Keep any preceding dirty fence until the new renderer synchronizes.
        Ok(Registration {
            generation: state.generation,
        })
    }

    fn update(&self, request: DirtyRequest) -> Result<(), String> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| "Editor close protection is unavailable")?;
        if request.generation != state.generation || request.sequence <= state.sequence {
            return Err(
                "Editor state changed. Retry after the latest draft state is saved.".into(),
            );
        }
        state.sequence = request.sequence;
        state.dirty = request.dirty;
        state.confirmed = false;
        Ok(())
    }

    fn confirm(&self, request: ConfirmRequest) -> Result<(), String> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| "Editor close protection is unavailable")?;
        if request.generation != state.generation
            || request.sequence != state.sequence
            || state.sequence == 0
        {
            return Err("Editor drafts changed. Review them before closing again.".into());
        }
        state.confirmed = true;
        Ok(())
    }

    /// Handoff requires saved buffers even when a previous close was confirmed.
    pub fn ensure_saved(&self) -> Result<(), String> {
        let state = self.0.lock().map_err(|_| "Editor state is unavailable")?;
        if state.dirty {
            Err("Save all editor buffers before continuing with another provider.".into())
        } else {
            Ok(())
        }
    }

    /// Returns true when the native ExitRequested event must be prevented.
    pub fn should_prevent_exit(&self) -> bool {
        self.0
            .lock()
            .map(|state| state.dirty && !state.confirmed)
            .unwrap_or(true)
    }
}

#[tauri::command]
pub fn register_editor_lifecycle(
    state: State<'_, EditorLifecycle>,
) -> Result<Registration, String> {
    state.register()
}

#[tauri::command]
pub fn set_editor_dirty(
    state: State<'_, EditorLifecycle>,
    request: DirtyRequest,
) -> Result<(), String> {
    state.update(request)
}

#[tauri::command]
pub fn confirm_editor_exit(
    app: tauri::AppHandle,
    state: State<'_, EditorLifecycle>,
    request: ConfirmRequest,
) -> Result<(), String> {
    state.confirm(request)?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_quit_is_fenced_until_the_exact_draft_state_is_confirmed() {
        let lifecycle = EditorLifecycle::default();
        assert!(!lifecycle.should_prevent_exit());
        let registration = lifecycle.register().unwrap();
        lifecycle
            .update(DirtyRequest {
                generation: registration.generation,
                sequence: 1,
                dirty: true,
            })
            .unwrap();
        assert!(lifecycle.should_prevent_exit());
        assert!(lifecycle
            .confirm(ConfirmRequest {
                generation: registration.generation,
                sequence: 0
            })
            .is_err());
        assert!(lifecycle.should_prevent_exit());
        lifecycle
            .confirm(ConfirmRequest {
                generation: registration.generation,
                sequence: 1,
            })
            .unwrap();
        assert!(!lifecycle.should_prevent_exit());
        lifecycle
            .update(DirtyRequest {
                generation: registration.generation,
                sequence: 2,
                dirty: true,
            })
            .unwrap();
        assert!(lifecycle.should_prevent_exit());
        lifecycle
            .update(DirtyRequest {
                generation: registration.generation,
                sequence: 3,
                dirty: false,
            })
            .unwrap();
        assert!(!lifecycle.should_prevent_exit());
    }

    #[test]
    fn late_old_renderer_and_out_of_order_updates_cannot_clear_new_drafts() {
        let lifecycle = EditorLifecycle::default();
        let old = lifecycle.register().unwrap();
        lifecycle
            .update(DirtyRequest {
                generation: old.generation,
                sequence: 1,
                dirty: true,
            })
            .unwrap();
        let current = lifecycle.register().unwrap();
        assert!(lifecycle.should_prevent_exit());
        lifecycle
            .update(DirtyRequest {
                generation: current.generation,
                sequence: 2,
                dirty: true,
            })
            .unwrap();
        for request in [
            DirtyRequest {
                generation: old.generation,
                sequence: 500,
                dirty: false,
            },
            DirtyRequest {
                generation: current.generation,
                sequence: 1,
                dirty: false,
            },
        ] {
            assert!(lifecycle.update(request).is_err());
            assert!(lifecycle.should_prevent_exit());
        }
        assert!(lifecycle
            .confirm(ConfirmRequest {
                generation: old.generation,
                sequence: 2
            })
            .is_err());
    }
}
