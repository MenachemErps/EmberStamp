// RetroDate desktop app: the Tauri shell around `ember-core` (the engine crate keeps that name).
//
//   commands/   thin #[tauri::command] functions - argument plumbing only
//   services/   the work: scanning jobs, AI helpers, previews, settings, decisions, the log
//   state.rs    what the app remembers while it runs

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod services;
mod state;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            // The program used to be called Emberstamp and kept its data under another folder name: copy it across, once.
            let adopted = services::migrate::adopt_old_data(&dir);
            let state = state::AppState::load(dir.clone());
            services::logger::init(dir.clone(), state.settings().log_level);
            match adopted {
                Ok(true) => services::logger::write(
                    1,
                    "copied the settings, taught readers and remembered work of the old Emberstamp program (the old folder was left as it was)",
                ),
                Ok(false) => {}
                Err(e) => services::logger::write(1, &format!("could not copy the old Emberstamp data: {e}")),
            }
            // Use the reader the app taught itself last time (the built-in one if there is none, or it cannot be loaded).
            services::teach::apply_active(&dir);
            // Likewise the stamp finder: yours if you chose one and it loads, otherwise Will Pike's built-in one.
            services::finder_teach::apply_active(&dir);
            // Whether your review work is remembered (Settings > Your work).
            services::saved_work::init(&dir);
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::settings::get_settings,
            commands::settings::save_settings,
            commands::settings::test_ai,
            commands::settings::log_info,
            commands::settings::log_tail,
            commands::settings::clear_log,
            commands::settings::open_log_folder,
            commands::settings::marks_info,
            commands::settings::training_info,
            commands::settings::training_save_all,
            commands::crops::crops_pending,
            commands::crops::crops_accept,
            commands::crops::crops_remove,
            commands::work::work_status,
            commands::work::work_set_off,
            commands::work::work_check,
            commands::work::work_restore,
            commands::work::work_forget,
            commands::backup::backup_data,
            commands::spots::remember_spot,
            commands::spots::learn_spots,
            commands::spots::update_spots,
            commands::library::start_scan,
            commands::library::cancel_scan,
            commands::library::get_records,
            commands::library::clear_records,
            commands::review::photo_preview,
            commands::review::stamp_views,
            commands::review::read_area,
            commands::review::read_corner,
            commands::review::read_enhanced,
            commands::review::ai_read,
            commands::review::set_date,
            commands::review::confirm,
            commands::review::confirm_agreeing,
            commands::review::undo_decision,
            commands::review::reread_with_neighbors,
            commands::review::set_rotation,
            commands::review::auto_rotate,
            commands::review::auto_rotate_all,
            commands::export::export_photos,
            commands::export::reveal,
            commands::teach::teach_status,
            commands::teach::teach_start,
            commands::teach::teach_stop,
            commands::teach::teach_use,
            commands::teach::teach_delete,
            commands::teach::teach_export,
            commands::teach::teach_keep,
            commands::teach::teach_add_folder,
            commands::teach::teach_remove_folder,
            commands::teach::teach_reread_unsure,
            commands::finder::finder_status,
            commands::finder::finder_start,
            commands::finder::finder_stop,
            commands::finder::finder_dismiss,
            commands::finder::finder_use,
            commands::finder::finder_delete,
            commands::finder::finder_import,
            commands::finder::finder_export,
            commands::finder::finder_keep_anyway,
        ])
        .run(tauri::generate_context!())
        .expect("error while running RetroDate");
}
