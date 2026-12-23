use super::*;
use crate::client::shell::keep_awake::KeepAwake;

fn state(button: bool) -> ClientShellState {
    let mut config = Config::default();
    config.ui.caffeinate_button = button;
    config.keys.toggle_caffeinate = crate::config::BindingConfig::one("prefix+shift+c");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

/// Stands in for the platform helper so tests never touch power settings.
#[cfg(unix)]
fn helper(seconds: &str) -> KeepAwake {
    KeepAwake::from_child(
        std::process::Command::new("sleep")
            .arg(seconds)
            .spawn()
            .expect("spawn helper"),
    )
}

fn shows_button(state: &mut ClientShellState, cols: u16) -> bool {
    let frame = state.compose(cols, 24).expect("composed frame");
    frame_rows(&frame)[0].contains(" awake ")
}

#[test]
fn button_is_opt_in_and_yields_to_tabs() {
    assert!(!shows_button(&mut state(false), 106));
    let mut state = state(true);
    assert!(shows_button(&mut state, 106));
    assert_eq!(state.hits.keep_awake.right(), 106);
    assert!(state
        .hits
        .new_tab
        .intersection(state.hits.keep_awake)
        .is_empty());

    state.config.mobile_width_threshold = 10;
    assert!(!shows_button(&mut state, 45));
    assert!(state.hits.keep_awake.is_empty());
}

#[cfg(unix)]
#[test]
fn key_and_click_turn_it_off_and_release_the_helper() {
    for click in [true, false] {
        // The indicator shows while active even without the button.
        let mut state = state(false);
        state.keep_awake = Some(helper("60"));
        assert!(shows_button(&mut state, 106));
        let outcome = if click {
            let button = state.hits.keep_awake;
            state.handle_raw_events(vec![crate::raw_input::RawInputEvent::Mouse(MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: button.x + 1,
                row: button.y,
                modifiers: KeyModifiers::empty(),
            })])
        } else {
            state.handle_input_bytes(b"\x02C")
        };
        assert!(outcome.repaint);
        assert!(outcome.actions.is_empty());
        assert!(state.keep_awake.is_none());
        assert!(!shows_button(&mut state, 106));
    }
}

#[cfg(unix)]
#[test]
fn indicator_clears_when_the_helper_exits() {
    let mut state = state(true);
    state.keep_awake = Some(helper("60"));
    assert!(!state.tick_keep_awake());
    state.keep_awake = Some(helper("0"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !state.tick_keep_awake() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(state.keep_awake.is_none());
}
