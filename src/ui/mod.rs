//! Rendering, split by what each module draws.
//!
//! `chrome` owns the frame: tab strip, footer, and which view gets the body. `text` and `panel`
//! hold the shared formatting and widget builders. The rest render one tab each.

mod chrome;
mod containers;
mod dashboard;
mod images;
mod networks;
mod panel;
mod text;
mod volumes;

pub use chrome::draw;

#[cfg(test)]
mod render_tests {

    use crate::app::{AppState, PendingContainerAction};
    use crate::docker::types::ContainerRow;
    use crate::events::{AppScreen, ContainerLifecycleAction, MainView};
    use ratatui::{Terminal, backend::TestBackend};

    /// Whole rendered frame as one string, so assertions can look for wrapped text.
    fn render(state: &mut AppState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, state)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    fn containers_list() -> AppState {
        let mut state = AppState::new();
        state.view = MainView::Containers;
        state.screen = AppScreen::List;
        state.containers = vec![ContainerRow {
            id: "aaaaaaaaaaaa".into(),
            full_id: "aaaaaaaaaaaa0000".into(),
            names: "web".into(),
            stack: "—".into(),
            image: "nginx".into(),
            state: "running".into(),
            status: "Up".into(),
            running: true,
            created: "—".into(),
        }];
        state.table_state.select(Some(0));
        state
    }

    #[test]
    fn containers_footer_advertises_shift_k_for_kill() {
        let mut state = containers_list();
        let frame = render(&mut state);
        assert!(
            frame.contains("K: kill"),
            "footer must show the new binding"
        );
        assert!(
            !frame.contains("· k: kill"),
            "footer must not still advertise lowercase k"
        );
    }

    #[test]
    fn global_hints_reach_the_footer() {
        let mut state = containers_list();
        let frame = render(&mut state);
        assert!(
            frame.contains("Enter: details"),
            "global hints are rendered"
        );
        assert!(frame.contains("q: quit"));
    }

    #[test]
    fn confirmation_dialog_renders_action_and_container() {
        let mut state = containers_list();
        state.container_action_confirm = Some(PendingContainerAction {
            action: ContainerLifecycleAction::Kill,
            container_id: "aaaaaaaaaaaa0000".into(),
            label: "aaaaaaaaaaaa — web".into(),
        });
        let frame = render(&mut state);
        assert!(frame.contains("Kill container?"), "dialog title: {frame:?}");
        assert!(frame.contains("SIGKILL"), "dialog explains the consequence");
        assert!(frame.contains("web"), "dialog names the target container");
        assert!(frame.contains("cancel"), "dialog offers a way out");
    }

    #[test]
    fn remove_confirmation_says_it_force_removes() {
        let mut state = containers_list();
        state.container_action_confirm = Some(PendingContainerAction {
            action: ContainerLifecycleAction::Remove,
            container_id: "aaaaaaaaaaaa0000".into(),
            label: "aaaaaaaaaaaa — web".into(),
        });
        let frame = render(&mut state);
        assert!(
            frame.contains("Remove container?"),
            "dialog title: {frame:?}"
        );
        assert!(frame.contains("force-removed"));
    }
}
