//! Opt-in persistent normal mode (`ui.normal_mode`).
//!
//! While active, prefix bindings run from bare keys and the mode survives each
//! action. Other modes and dialogs suspend it: they finish by returning to
//! `Terminal`, which `reconcile_normal_mode` turns back into `Normal`.

use super::*;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

/// How long to wait for a response before dropping input typed after an action.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to wait for the projection after a response that may change nothing.
const PROJECTION_GRACE: Duration = Duration::from_millis(100);

/// Holds input typed after a normal-mode action until its result is visible.
///
/// Actions resolve their target from the client's snapshot, so `h` then `x`
/// would otherwise close the pane that was focused before `h` took effect.
#[derive(Debug)]
pub(super) struct NormalInputBarrier {
    request_id: String,
    focused_pane_id: Option<String>,
    /// Snapshot revision when the response arrived.
    response_revision: Option<u64>,
    deadline: Instant,
}

impl ClientShellState {
    pub(super) fn enter_normal_mode(&mut self, outcome: &mut ClientShellInput) {
        self.normal_mode_active = true;
        self.mode = ClientShellMode::Normal;
        outcome.repaint = true;
    }

    fn exit_normal_mode(&mut self, outcome: &mut ClientShellInput) {
        self.normal_mode_active = false;
        if self.copy_or_terminal_mode() == ClientShellMode::Copy {
            // Leaving normal mode always means typing, even from a copy session.
            self.exit_copy_mode(false, outcome);
        }
        self.mode = ClientShellMode::Terminal;
        outcome.repaint = true;
    }

    /// Persist the option and enter or leave normal mode to match it.
    pub(super) fn toggle_normal_mode_option(&mut self, outcome: &mut ClientShellInput) {
        let enabled = !self.config.normal_mode;
        if self.save_settings_edit(crate::config::ConfigEdit::NormalMode(enabled), outcome) {
            self.config.normal_mode = enabled;
            self.normal_mode_active = enabled;
            self.reconcile_normal_mode();
            // The reserved mode bar row appears or goes away.
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
    }

    /// Restore normal mode after an action, dialog, or snapshot left the client
    /// in terminal mode, and drop it when the option is turned off.
    pub(super) fn reconcile_normal_mode(&mut self) {
        if !self.config.normal_mode {
            self.normal_mode_active = false;
            if self.mode == ClientShellMode::Normal {
                self.mode = self.copy_or_terminal_mode();
            }
        } else if self.normal_mode_active && self.mode == ClientShellMode::Terminal {
            self.mode = ClientShellMode::Normal;
        }
    }

    /// Mouse interactions with panes work the same in terminal and normal mode.
    pub(super) fn pane_mouse_mode(&self) -> bool {
        matches!(
            self.mode,
            ClientShellMode::Terminal | ClientShellMode::Normal
        )
    }

    pub(super) fn route_normal_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let held = key.kind == KeyEventKind::Repeat;
        let matches =
            |code, modifiers| crate::config::terminal_key_matches_combo(key, (code, modifiers));
        if !held
            && (matches(KeyCode::Esc, KeyModifiers::empty())
                || matches(KeyCode::Char('i'), KeyModifiers::empty())
                || self.config.keybinds.matches_prefix(key))
        {
            self.exit_normal_mode(outcome);
            return;
        }

        let keybinds = &self.config.keybinds.keybinds;
        let binding = crate::input::resolve_direct_binding(keybinds, key)
            .or_else(|| crate::input::resolve_prefix_binding(keybinds, key))
            .or_else(|| normal_mode_extra(key).map(crate::input::KeybindMatch::Action));
        if let Some(binding) = binding {
            if held && !repeats_while_held(&binding) {
                return;
            }
            self.record_binding(binding, outcome);
            self.reconcile_normal_mode();
            outcome.repaint = true;
        } else if !held && matches(KeyCode::Char('['), KeyModifiers::CONTROL) {
            // Ctrl+[ is Esc on legacy terminals.
            self.exit_normal_mode(outcome);
        }
        // Unbound keys are swallowed so a typo never reaches the pane.
    }

    /// Called after each key, so confirmed dialogs hold later input as well.
    pub(super) fn raise_normal_input_barrier(&mut self, actions: &[ClientShellAction]) {
        if self.mode != ClientShellMode::Normal {
            return;
        }
        let Some(request_id) = actions.iter().rev().find_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(request.id.clone()),
            _ => None,
        }) else {
            return;
        };
        self.normal_input_barrier = Some(NormalInputBarrier {
            request_id,
            focused_pane_id: self.focused_pane_id(),
            response_revision: None,
            deadline: Instant::now() + RESPONSE_TIMEOUT,
        });
    }

    /// Note a response. The server answers before it sends the new projection.
    pub(super) fn note_normal_input_response(
        &mut self,
        request_id: &str,
        result: &Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) {
        if self
            .normal_input_barrier
            .as_ref()
            .is_none_or(|barrier| barrier.request_id != request_id)
        {
            return;
        }
        let unchanged = match result {
            Ok(crate::api::schema::ResponseResult::PaneFocusDirection { focus }) => !focus.changed,
            Ok(_) => false,
            Err(_) => true,
        };
        let focused_pane_id = self.focused_pane_id();
        let revision = self.snapshot.as_deref().map(|snapshot| snapshot.revision);
        let Some(barrier) = self.normal_input_barrier.as_mut() else {
            return;
        };
        if unchanged || revision.is_none() || barrier.focused_pane_id != focused_pane_id {
            self.normal_input_barrier = None;
        } else {
            barrier.response_revision = revision;
            barrier.deadline = Instant::now() + PROJECTION_GRACE;
        }
    }

    fn settle_normal_input_barrier(&mut self, now: Instant) {
        let Some(barrier) = self.normal_input_barrier.as_ref() else {
            return;
        };
        let projected = barrier.response_revision.is_some_and(|revision| {
            self.snapshot.as_deref().is_none_or(|snapshot| {
                snapshot.revision != revision
                    && self
                        .pane_surface
                        .as_ref()
                        .is_some_and(|surface| surface.projection_revision >= snapshot.revision)
            })
        });
        let expired = now >= barrier.deadline;
        if !projected && !expired {
            return;
        }
        if expired && barrier.response_revision.is_none() {
            // The result is unknown, so replaying the input could hit the wrong pane.
            self.normal_input_queue.clear();
        }
        self.normal_input_barrier = None;
    }

    /// Queue input behind an unfinished normal-mode action. Returns the event
    /// when it can be handled now.
    pub(super) fn defer_normal_input(
        &mut self,
        event: crate::raw_input::RawInputEvent,
    ) -> Option<crate::raw_input::RawInputEvent> {
        use crate::raw_input::RawInputEvent;

        self.settle_normal_input_barrier(Instant::now());
        if self.normal_input_barrier.is_none() && self.normal_input_queue.is_empty() {
            return Some(event);
        }
        match event {
            // Held keys move at the speed the server can follow.
            RawInputEvent::Key(key) if key.kind == KeyEventKind::Repeat => None,
            RawInputEvent::Key(_) | RawInputEvent::Text(_) | RawInputEvent::Paste(_) => {
                self.normal_input_queue.push(event);
                None
            }
            event => Some(event),
        }
    }

    /// Handle queued input once the action before it is visible.
    pub(crate) fn release_normal_input(&mut self, now: Instant) -> Option<ClientShellInput> {
        self.settle_normal_input_barrier(now);
        if self.normal_input_barrier.is_some() || self.normal_input_queue.is_empty() {
            return None;
        }
        // Events after the next action in this batch are queued again.
        let events = std::mem::take(&mut self.normal_input_queue);
        Some(self.handle_raw_events(events))
    }

    pub(super) fn normal_input_deadline(&self) -> Option<Instant> {
        if self.normal_input_queue.is_empty() {
            return None;
        }
        let Some(barrier) = self.normal_input_barrier.as_ref() else {
            return Some(Instant::now());
        };
        // Poll closely while the new projection is in flight.
        Some(if barrier.response_revision.is_some() {
            barrier
                .deadline
                .min(Instant::now() + Duration::from_millis(5))
        } else {
            barrier.deadline
        })
    }

    pub(super) fn reset_normal_input(&mut self) {
        self.normal_input_barrier = None;
        self.normal_input_queue.clear();
    }
}

/// Holding a key may keep moving, but must not keep creating or closing things.
fn repeats_while_held(binding: &crate::input::KeybindMatch) -> bool {
    use crate::input::{KeybindAction, KeybindMatch};

    matches!(
        binding,
        KeybindMatch::Action(
            KeybindAction::FocusPaneLeft
                | KeybindAction::FocusPaneDown
                | KeybindAction::FocusPaneUp
                | KeybindAction::FocusPaneRight
                | KeybindAction::CyclePaneNext
                | KeybindAction::CyclePanePrevious
                | KeybindAction::PreviousTab
                | KeybindAction::NextTab
                | KeybindAction::PreviousWorkspace
                | KeybindAction::NextWorkspace
                | KeybindAction::PreviousAgent
                | KeybindAction::NextAgent
                | KeybindAction::ResizePaneLeft
                | KeybindAction::ResizePaneDown
                | KeybindAction::ResizePaneUp
                | KeybindAction::ResizePaneRight
        )
    )
}

/// Bare keys for actions without a default prefix binding. User bindings win.
fn normal_mode_extra(key: &crate::input::TerminalKey) -> Option<crate::input::KeybindAction> {
    use crate::input::KeybindAction;

    const NONE: KeyModifiers = KeyModifiers::empty();
    [
        (KeyCode::Char('a'), NONE, KeybindAction::NextAgent),
        (
            KeyCode::Char('a'),
            KeyModifiers::SHIFT,
            KeybindAction::PreviousAgent,
        ),
        (KeyCode::Down, NONE, KeybindAction::NextWorkspace),
        (KeyCode::Up, NONE, KeybindAction::PreviousWorkspace),
        (KeyCode::Left, NONE, KeybindAction::FocusPaneLeft),
        (KeyCode::Right, NONE, KeybindAction::FocusPaneRight),
        (KeyCode::Char(';'), NONE, KeybindAction::LastPane),
    ]
    .into_iter()
    .find_map(|(code, modifiers, action)| {
        crate::config::terminal_key_matches_combo(key, (code, modifiers)).then_some(action)
    })
}
