//! "Look around": the whole app with the host that isn't there. Needs no network.

use std::time::Duration;

use gm_cli::Desktop;
use goatty_mobile_core::demo;
use goatty_mobile_core::pane::ProgramState;
use goatty_mobile_core::workspace::act::{Side, WorkspaceAction};

const LIMIT: Duration = Duration::from_secs(10);

#[test]
fn looking_around() {
    let dir = tempfile::tempdir().unwrap();
    let (app, os) = Desktop::app(dir.path().to_path_buf()).unwrap();
    app.look_around().unwrap();
    let front = || {
        let w = app.workspace()?;
        let tab = w.tabs.iter().find(|t| Some(t.id) == w.active)?.clone();
        let spot = tab.panes.iter().find(|p| p.session == tab.focused)?.clone();
        Some((w, tab, spot))
    };
    let pane = os.wait_for(LIMIT, || app.pane(front()?.2.pane?)).expect("a shell");
    let text = || pane.screen_text().iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    os.wait_for(LIMIT, || text().contains("This is a demo").then_some(())).expect("the greeting");
    let (w, tab, _) = front().unwrap();
    assert_eq!((w.name.as_str(), w.tabs.len(), w.detached.len(), tab.panes.len()), ("Weather", 2, 1, 2));

    pane.compose("cat Cargo.toml".into(), true);
    os.wait_for(LIMIT, || text().contains("version = \"0.2.0\"").then_some(())).expect("the file");

    // The agent waits, and goes on when it's told to.
    let asking = os.wait_for(LIMIT, || {
        let start = app.start_view();
        start.agents.into_iter().find(|a| a.report.as_ref().is_some_and(|r| r.state == ProgramState::Blocked))
    });
    let asking = asking.expect("the agent asks");
    app.act(WorkspaceAction::SelectTab { tab: asking.tab.unwrap() }).unwrap();
    let agent = os.wait_for(LIMIT, || app.pane(front()?.2.pane?)).unwrap();
    agent.compose("1".into(), false);
    let lines = || agent.screen_text().join("\n");
    os.wait_for(Duration::from_secs(20), || lines().contains("All 8 tests pass").then_some(())).expect("the agent is done");

    // Everything else is as with a real host.
    app.act(WorkspaceAction::Split { side: Side::Right }).unwrap();
    os.wait_for(LIMIT, || (front()?.1.panes.len() == 2).then_some(())).expect("the split");
    app.act(WorkspaceAction::NewTab { host: None }).unwrap();
    os.wait_for(LIMIT, || (front()?.0.tabs.len() == 3 && app.workspace()?.saved).then_some(())).expect("a third tab");
    app.forget_host(demo::ID.into()).unwrap();
    assert!(app.hosts().is_empty() && app.workspace().is_none() && app.start_view().workspaces.is_empty());

    // Again, from the start, and it stays connected.
    app.look_around().unwrap();
    os.wait_for(LIMIT, || (front()?.1.panes.len() == 2 && front()?.2.pane.is_some()).then_some(())).expect("the first two panes");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(app.hosts()[0].phase, goatty_mobile_core::conn::Phase::Connected);
    assert_eq!(app.workspace().unwrap().tabs.len(), 2);
}
