//! Keeps the display of the machine running this client awake on request.
//!
//! This is client presentation state: it affects the local display, so a remote
//! server neither knows about it nor needs to support it.

use super::*;

const LABEL: &str = " awake ";
const GAP: u16 = 1;

/// A running keep-awake helper. Dropping it lets the display sleep again.
pub(super) struct KeepAwake(std::process::Child);

impl KeepAwake {
    fn start() -> std::io::Result<Self> {
        crate::platform::keep_display_awake().map(Self)
    }

    fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    #[cfg(test)]
    pub(super) fn from_child(child: std::process::Child) -> Self {
        Self(child)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl ClientShellState {
    pub(super) fn toggle_keep_awake(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if self.keep_awake.take().is_some() {
            return;
        }
        match KeepAwake::start() {
            Ok(helper) => self.keep_awake = Some(helper),
            Err(error) => {
                self.set_endpoint_error(format!("could not keep the display awake: {error}"))
            }
        }
    }

    /// Clear the indicator when the helper was stopped from outside Herdr.
    pub(crate) fn tick_keep_awake(&mut self) -> bool {
        if self
            .keep_awake
            .as_mut()
            .is_some_and(|helper| !helper.running())
        {
            self.keep_awake = None;
            return true;
        }
        false
    }
}

/// Split the button off the right end of the tab bar. The indicator also shows
/// while active when the button is disabled, so the state is never hidden.
pub(super) fn split_tab_bar(tab_bar: Rect, button: bool, active: bool) -> (Rect, Rect) {
    let width = LABEL.len() as u16;
    let reserved = width.saturating_add(GAP);
    let fits = tab_bar.width.saturating_sub(reserved) >= render::MIN_TAB_STRIP_WIDTH;
    if tab_bar.is_empty() || !fits || !(button || active) {
        return (tab_bar, Rect::default());
    }
    (
        Rect {
            width: tab_bar.width - reserved,
            ..tab_bar
        },
        Rect::new(tab_bar.right() - width, tab_bar.y, width, 1),
    )
}

pub(super) fn render_button(buffer: &mut Buffer, area: Rect, active: bool, palette: &Palette) {
    if area.is_empty() {
        return;
    }
    let gap = Rect::new(area.x.saturating_sub(GAP), area.y, GAP, 1);
    buffer.set_style(gap, Style::default().bg(palette.panel_bg));
    let style = if active {
        Style::default()
            .fg(panel_contrast_fg(palette))
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.overlay0).bg(palette.surface0)
    };
    render::put_text(buffer, area.x, area.y, area.width, LABEL, style);
}
