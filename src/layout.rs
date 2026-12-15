//! Responsive layout rules with no GPUI dependency, so they can be tested.
//!
//! Wide windows dock the catalog sidebar beside the grid. Below
//! `DRAWER_BREAKPOINT` the sidebar is hidden and opens as an overlay drawer,
//! so the grid keeps the whole width.

use crate::theme::size::DRAWER_BREAKPOINT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The sidebar sits beside the grid.
    Docked,
    /// The sidebar is an overlay opened on request.
    Drawer,
}

impl Mode {
    pub fn for_width(width: f32) -> Self {
        if width < DRAWER_BREAKPOINT {
            Self::Drawer
        } else {
            Self::Docked
        }
    }
}

/// Whether the sidebar is showing, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SidebarState {
    /// The user hid the docked sidebar. Kept while the window is narrow, so
    /// widening it again restores what they chose.
    collapsed: bool,
    drawer_open: bool,
}

impl SidebarState {
    /// What the toggle button and Cmd-B do in this mode.
    pub fn toggle(&mut self, mode: Mode) {
        match mode {
            Mode::Docked => self.collapsed = !self.collapsed,
            Mode::Drawer => self.drawer_open = !self.drawer_open,
        }
    }

    /// The window crossed the breakpoint. An open drawer does not carry over
    /// into the docked layout, or back into the next narrow one.
    pub fn mode_changed(&mut self) {
        self.drawer_open = false;
    }

    /// Closes the drawer; returns whether it was open.
    pub fn close_drawer(&mut self) -> bool {
        std::mem::take(&mut self.drawer_open)
    }

    /// The sidebar docked beside the grid.
    pub fn docked(&self, mode: Mode) -> bool {
        mode == Mode::Docked && !self.collapsed
    }

    /// The sidebar floating over the grid.
    pub fn drawer(&self, mode: Mode) -> bool {
        mode == Mode::Drawer && self.drawer_open
    }

    /// What the toggle shows and announces.
    pub fn open(&self, mode: Mode) -> bool {
        self.docked(mode) || self.drawer(mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_breakpoint_is_1040_px() {
        assert_eq!(Mode::for_width(1280.), Mode::Docked);
        assert_eq!(Mode::for_width(1040.), Mode::Docked);
        assert_eq!(Mode::for_width(1039.5), Mode::Drawer);
        assert_eq!(Mode::for_width(900.), Mode::Drawer);
    }

    #[test]
    fn wide_windows_dock_the_sidebar_until_it_is_collapsed() {
        let mut sidebar = SidebarState::default();
        assert!(sidebar.docked(Mode::Docked));
        assert!(sidebar.open(Mode::Docked));
        sidebar.toggle(Mode::Docked);
        assert!(!sidebar.docked(Mode::Docked));
        assert!(!sidebar.open(Mode::Docked));
        sidebar.toggle(Mode::Docked);
        assert!(sidebar.docked(Mode::Docked));
    }

    #[test]
    fn narrow_windows_start_with_the_drawer_closed() {
        let sidebar = SidebarState::default();
        assert!(!sidebar.docked(Mode::Drawer));
        assert!(!sidebar.drawer(Mode::Drawer));
        assert!(!sidebar.open(Mode::Drawer));
    }

    #[test]
    fn the_toggle_opens_and_closes_the_drawer() {
        let mut sidebar = SidebarState::default();
        sidebar.toggle(Mode::Drawer);
        assert!(sidebar.drawer(Mode::Drawer));
        assert!(sidebar.open(Mode::Drawer));
        assert!(sidebar.close_drawer());
        assert!(!sidebar.close_drawer(), "already closed");
        sidebar.toggle(Mode::Drawer);
        sidebar.toggle(Mode::Drawer);
        assert!(!sidebar.drawer(Mode::Drawer));
    }

    #[test]
    fn the_drawer_does_not_touch_the_docked_choice() {
        let mut sidebar = SidebarState::default();
        sidebar.toggle(Mode::Docked); // collapse while wide
        sidebar.toggle(Mode::Drawer); // open the drawer while narrow
        sidebar.mode_changed();
        // Widened again: still collapsed, and no drawer left behind.
        assert!(!sidebar.docked(Mode::Docked));
        sidebar.toggle(Mode::Docked);
        assert!(sidebar.docked(Mode::Docked));
        sidebar.mode_changed();
        assert!(!sidebar.drawer(Mode::Drawer), "narrow again: drawer closed");
    }

    #[test]
    fn a_drawer_open_when_the_window_widens_does_not_reappear() {
        let mut sidebar = SidebarState::default();
        sidebar.toggle(Mode::Drawer);
        sidebar.mode_changed();
        assert!(!sidebar.drawer(Mode::Drawer));
        assert!(sidebar.docked(Mode::Docked));
    }
}
