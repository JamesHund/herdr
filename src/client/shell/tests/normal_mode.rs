use super::*;

const PREFIX: &[u8] = &[0x02];

fn state(normal_mode: bool) -> ClientShellState {
    let mut config = Config::default();
    config.ui.normal_mode = normal_mode;
    let mut projected = snapshot();
    let mut tab = projected.tabs[0].clone();
    tab.tab_id = "tab_2".into();
    tab.number = 2;
    tab.focused = false;
    projected.tabs.push(tab);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.compose(106, 24).unwrap();
    state
}

/// Pretend the previous action is already visible.
fn settle(state: &mut ClientShellState) {
    state.normal_input_barrier = None;
}

fn reached_pane(outcome: &ClientShellInput) -> bool {
    !outcome.requests.is_empty()
}

#[test]
fn normal_mode_is_opt_in() {
    let mut state = state(false);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    state.handle_input_bytes(PREFIX);
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn starts_in_normal_mode_and_chains_actions() {
    let mut state = state(true);
    assert_eq!(state.mode, ClientShellMode::Normal);
    for key in [&b"v"[..], b"-", b"n", b"p", b"2", b"z"] {
        let outcome = state.handle_input_bytes(key);
        assert!(!outcome.actions.is_empty(), "{key:?}");
        assert!(!reached_pane(&outcome), "{key:?}");
        assert_eq!(state.mode, ClientShellMode::Normal, "{key:?}");
        settle(&mut state);
    }
}

#[test]
fn exit_keys_return_to_typing_and_prefix_reenters() {
    for exit in [&b"i"[..], b"\x1b", PREFIX] {
        let mut state = state(true);
        let outcome = state.handle_input_bytes(exit);
        assert!(!reached_pane(&outcome), "{exit:?}");
        assert_eq!(state.mode, ClientShellMode::Terminal, "{exit:?}");
        assert!(reached_pane(&state.handle_input_bytes(b"x")), "{exit:?}");
        state.compose(106, 24).unwrap();
        assert_eq!(state.mode, ClientShellMode::Terminal, "{exit:?}");
        state.handle_input_bytes(PREFIX);
        assert_eq!(state.mode, ClientShellMode::Normal, "{exit:?}");
    }
}

#[test]
fn unbound_keys_and_paste_never_reach_the_pane() {
    let mut state = state(true);
    for input in [&b"y"[..], b"\r", b"\x1b[200~rm -rf\x1b[201~"] {
        let outcome = state.handle_input_bytes(input);
        assert!(outcome.actions.is_empty(), "{input:?}");
        assert!(!reached_pane(&outcome), "{input:?}");
        assert_eq!(state.mode, ClientShellMode::Normal, "{input:?}");
    }
}

#[test]
fn dialogs_and_other_modes_return_to_normal_mode() {
    let mut state = state(true);
    // Rename accepts typed text, including the exit key, then returns.
    state.handle_input_bytes(b"T");
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Rename(_))));
    state.handle_input_bytes(b"i");
    assert!(state.overlay.is_some());
    state.handle_input_bytes(b"\r");
    settle(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.mode, ClientShellMode::Normal);

    for (enter, mode) in [
        (&b"r"[..], ClientShellMode::Resize),
        (b"w", ClientShellMode::Navigate),
    ] {
        state.handle_input_bytes(enter);
        assert_eq!(state.mode, mode);
        state.handle_input_bytes(b"\x1b");
        assert_eq!(state.mode, ClientShellMode::Normal);
    }

    state.open_confirm_close_overlay("ws_1".into());
    state.handle_input_bytes(b"\x1b");
    assert!(state.overlay.is_none());
    assert_eq!(state.mode, ClientShellMode::Normal);
}

#[test]
fn user_bindings_win_over_extras() {
    let action = |config: &Config| {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
        state.set_snapshot(Box::new(snapshot()));
        state.set_pane_surface(surface());
        state.handle_input_bytes(b"a");
        (state.mode, state.overlay.is_some())
    };
    let mut config = Config::default();
    config.ui.normal_mode = true;
    assert_eq!(action(&config), (ClientShellMode::Normal, false));
    config.keys.help = crate::config::BindingConfig::one("prefix+a");
    assert_eq!(action(&config), (ClientShellMode::Normal, true));
}

#[test]
fn normal_mode_shows_its_bar_and_hides_the_pane_cursor() {
    let mut state = state(true);
    let frame = state.compose(106, 24).unwrap();
    assert!(frame_rows(&frame).iter().any(|row| row.contains("NORMAL")));
    assert!(frame.cursor.is_none());
    state.handle_input_bytes(b"i");
    let frame = state.compose(106, 24).unwrap();
    assert!(!frame_rows(&frame).iter().any(|row| row.contains("NORMAL")));
    assert!(frame.cursor.is_some());
}

#[test]
fn turning_the_option_off_leaves_normal_mode() {
    let mut state = state(true);
    state.config.normal_mode = false;
    state.compose(106, 24).unwrap();
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

fn request(outcome: &ClientShellInput) -> (&str, &crate::api::schema::Method) {
    match outcome.actions.as_slice() {
        [ClientShellAction::Endpoint { request, .. }] => (&request.id, &request.method),
        other => panic!("expected one request, got {other:?}"),
    }
}

/// Two panes with `pane_1` focused at revision 1, or `pane_2` at revision 2.
fn two_panes(revision: u64) -> ClientShellSnapshot {
    let mut projected = snapshot();
    let mut pane = projected.panes[0].clone();
    pane.pane_id = "pane_2".into();
    pane.focused = revision > 1;
    projected.panes[0].focused = revision == 1;
    projected.panes.push(pane);
    projected.revision = revision;
    if revision > 1 {
        projected.focused_pane_id = Some("pane_2".into());
    }
    projected
}

fn two_pane_state() -> ClientShellState {
    let mut state = state(true);
    state.set_snapshot(Box::new(two_panes(1)));
    state
}

fn ok() -> Result<crate::api::schema::ResponseResult, ClientShellEndpointError> {
    Ok(crate::api::schema::ResponseResult::Ok {})
}

#[test]
fn chained_keys_wait_for_the_focus_change_they_follow() {
    let mut state = two_pane_state();
    // Move, close, leave, type: all in one read.
    let outcome = state.handle_input_bytes(b"lxiz");
    let id = request(&outcome).0.to_owned();
    assert!(!reached_pane(&outcome));
    let now = std::time::Instant::now();
    assert!(state.release_normal_input(now).is_none());

    // The response alone is not enough: the snapshot still has the old focus.
    state.handle_endpoint_result("boot-1", &id, ok());
    assert!(state.release_normal_input(now).is_none());

    state.set_snapshot(Box::new(two_panes(2)));
    let mut projected = surface();
    projected.projection_revision = 2;
    state.set_pane_surface(projected);
    let outcome = state.release_normal_input(now).expect("released");
    let (_, method) = request(&outcome);
    assert!(
        matches!(method, crate::api::schema::Method::PaneClose(target) if target.pane_id == "pane_2"),
        "{method:?}"
    );
    // The rest waits for the close in turn.
    assert!(!reached_pane(&outcome));
    assert_eq!(state.normal_input_queue.len(), 2);
}

#[test]
fn chained_keys_continue_when_nothing_changed_and_drop_without_a_response() {
    use std::time::{Duration, Instant};

    let mut state = two_pane_state();
    let id = request(&state.handle_input_bytes(b"zx")).0.to_owned();
    state.handle_endpoint_result("boot-1", &id, ok());
    let later = Instant::now() + Duration::from_millis(200);
    assert!(state.release_normal_input(later).is_some());

    let mut state = two_pane_state();
    state.handle_input_bytes(b"lx");
    let later = Instant::now() + Duration::from_secs(5);
    assert!(state.release_normal_input(later).is_none());
    assert!(state.normal_input_queue.is_empty());
    assert!(!state.handle_input_bytes(b"h").actions.is_empty());
}

#[test]
fn holding_a_key_moves_but_does_not_close_or_create() {
    // Kitty reports: 1 press, 2 repeat.
    for (code, repeats) in [(b'l', true), (b'x', false), (b'c', false), (b'v', false)] {
        let mut state = two_pane_state();
        state.config.prompt_new_tab_name = false;
        let press = state.handle_input_bytes(format!("\x1b[{code};1:1u").as_bytes());
        assert_eq!(press.actions.len(), 1, "{code}");
        settle(&mut state);
        let repeat = state.handle_input_bytes(format!("\x1b[{code};1:2u").as_bytes());
        assert_eq!(!repeat.actions.is_empty(), repeats, "{code}");
    }
}

#[test]
fn leaving_from_a_copy_session_returns_to_typing() {
    let mut state = state(true);
    let mut projected = surface();
    projected.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    projected.surface_revision = 2;
    state.set_pane_surface(projected);
    state.compose(106, 24).unwrap();
    state.handle_input_bytes(b"[");
    assert_eq!(state.mode, ClientShellMode::Copy);
    state.handle_input_bytes(PREFIX);
    assert_eq!(state.mode, ClientShellMode::Normal);
    state.handle_input_bytes(b"i");
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.copy_mode.is_none());
}

#[test]
fn keybinds_screen_shows_the_checkbox() {
    for enabled in [false, true] {
        let mut state = state(enabled);
        state.handle_input_bytes(if enabled { b"?" } else { b"\x02?" });
        let frame = state.compose(106, 24).unwrap();
        let mark = if enabled { "[x]" } else { "[ ]" };
        assert!(frame_rows(&frame)
            .iter()
            .any(|row| row.contains(&format!("{mark} sticky normal mode"))));
        assert!(!state.hits.help_normal_mode.is_empty());
    }
}
