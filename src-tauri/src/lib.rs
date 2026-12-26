mod agent_settings;
mod claude_hooks;
mod cockpit;
mod cockpit_root;
mod commands;
mod fsutil;
mod launch;
mod messaging;
mod monitoring;
mod providers;
mod pty;
#[cfg(test)]
mod test_support;
mod worktree;

use cockpit_root::{CockpitRoot, LAST_PROJECT_FILE_NAME};
use messaging::MessageBroker;
use monitoring::{log::configure_monitoring_log_root, runner::MonitoringManager};
use pty::{PtyEvent, PtyManager};
use std::path::Path;
#[cfg(desktop)]
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use worktree::WorktreeManager;

#[cfg(desktop)]
const DEV_MENU_ID_RELOAD: &str = "developer.reload";
#[cfg(desktop)]
const DEV_MENU_ID_OPEN_DEVTOOLS: &str = "developer.open-devtools";

#[cfg(desktop)]
fn setup_developer_menu(app: &AppHandle) -> tauri::Result<()> {
    let reload = MenuItemBuilder::with_id(DEV_MENU_ID_RELOAD, "Reload")
        .accelerator("CmdOrCtrl+R")
        .build(app)?;
    let open_devtools = MenuItemBuilder::with_id(DEV_MENU_ID_OPEN_DEVTOOLS, "Open DevTools")
        .accelerator("CmdOrCtrl+Shift+I")
        .build(app)?;
    let developer_submenu = SubmenuBuilder::new(app, "Developer")
        .items(&[&reload, &open_devtools])
        .build()?;
    let menu = MenuBuilder::new(app).item(&developer_submenu).build()?;
    app.set_menu(menu)?;
    Ok(())
}

/// Starts the background work that needs a project directory.
fn start_project_services(app: &AppHandle, cockpit_root: &Path) {
    configure_monitoring_log_root(cockpit_root);
    let pty = app.state::<PtyManager>().inner().clone();
    app.state::<MessageBroker>()
        .start_dispatcher(cockpit_root.to_path_buf(), pty);
    app.state::<MonitoringManager>()
        .start_runner_if_needed(app, cockpit_root);
}

fn connect_events(app: &AppHandle) {
    let handle = app.clone();
    app.state::<PtyManager>()
        .set_emitter(Box::new(move |event| {
            let _ = match event {
                PtyEvent::Output(output) => handle.emit("pty-output", output),
                PtyEvent::Activity(activity) => handle.emit("node-activity", activity),
            };
        }));
    let handle = app.clone();
    app.state::<MessageBroker>()
        .set_emitter(Box::new(move |changed| {
            let _ = handle.emit("cockpit-messages", changed);
        }));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .on_menu_event(|app, event| {
            if !cfg!(debug_assertions) {
                return;
            }
            if let Some(window) = app.get_webview_window("main") {
                if event.id() == DEV_MENU_ID_RELOAD {
                    let _ = window.eval("window.location.reload()");
                } else if event.id() == DEV_MENU_ID_OPEN_DEVTOOLS {
                    window.open_devtools();
                }
            }
        })
        .manage(PtyManager::default())
        .manage(WorktreeManager::default())
        .manage(MessageBroker::default())
        .manage(MonitoringManager::default())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            if cfg!(debug_assertions) {
                setup_developer_menu(app.handle())?;
            }
            connect_events(app.handle());
            let args: Vec<String> = std::env::args().skip(1).collect();
            let root = CockpitRoot::resolve_at_startup(
                std::env::var("COCKPIT_ROOT").ok().as_deref(),
                &args,
                app.path().app_config_dir()?.join(LAST_PROJECT_FILE_NAME),
            );
            if let Ok(path) = root.get() {
                start_project_services(app.handle(), path);
            }
            app.manage(root);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::project_status,
            commands::provider_snapshot,
            commands::project_select,
            commands::pty_create,
            commands::pty_write,
            commands::pty_resize,
            commands::pty_close,
            commands::node_activity_list,
            commands::worktree_create,
            commands::worktree_open,
            commands::worktree_close,
            commands::worktree_delete,
            commands::worktree_list,
            commands::worktree_title_info,
            commands::claude_prepare_worktree_hooks,
            commands::agent_settings_get,
            commands::agent_settings_save,
            commands::cockpit_list,
            commands::cockpit_get,
            commands::cockpit_create,
            commands::cockpit_save,
            commands::cockpit_delete,
            commands::cockpit_message_send,
            commands::cockpit_message_list,
            commands::cockpit_message_deliver,
            commands::cockpit_message_cancel,
            commands::monitoring_ingest_lifecycle_event,
            commands::monitoring_get_lifecycle_state,
            commands::task_register_definition,
            commands::task_transition_lifecycle,
            commands::task_get_lifecycle,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if matches!(event, RunEvent::Exit) {
            app_handle.state::<MonitoringManager>().request_stop();
            app_handle.state::<MessageBroker>().request_stop();
            app_handle.state::<PtyManager>().shutdown_all();
        }
    });
}
