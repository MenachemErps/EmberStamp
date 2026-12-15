//! Remembered stamp spots: where this camera prints its date (see `ember-core/src/spot.rs`).

use super::blocking;
use crate::services::settings_store::Settings;
use crate::state::{AppState, DateSource, ReviewStatus};
use ember_core::{layout, outward_rotation, spot, Rect, SpotMode, StampSpot};
use serde::Serialize;
use tauri::{AppHandle, Manager};

/// The settings as they are now, and a sentence to tell the user what happened.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotResult {
    pub settings: Settings,
    pub message: String,
}

/// Put `sp` in the list: in place of a spot that is already (nearly) there, else at the end. Returns its name.
fn upsert(spots: &mut Vec<StampSpot>, mut sp: StampSpot) -> String {
    if let Some(i) = spots.iter().position(|s| spot::same_place(s, &sp)) {
        sp.name = spots[i].name.clone();
        let name = sp.name.clone();
        spots[i] = sp;
        return name;
    }
    if sp.name.is_empty() {
        sp.name = format!("Spot {}", spots.len() + 1);
    }
    let name = sp.name.clone();
    spots.push(sp);
    name
}

/// Remembering a spot is a request to use it: turn the feature on if it was off.
fn switch_on(state: &AppState) -> Result<(), String> {
    let mut s = state.settings();
    if s.engine.spot_mode == SpotMode::Off {
        s.engine.spot_mode = SpotMode::Prefer;
        s.engine.spots.clear();
        s.save(&state.config_dir)?;
        if let Ok(mut cur) = state.settings.lock() {
            *cur = s;
        }
    }
    Ok(())
}

/// Remember the box you drew round a stamp as this camera's spot.
#[tauri::command]
pub async fn remember_spot(app: AppHandle, id: usize, rect: Rect) -> Result<SpotResult, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let img = state.image(id)?;
        let print = layout::print_rect(&img);
        let rot = outward_rotation(print, rect);
        let sp = spot::spot_from_box(print, rect, rot, "")
            .ok_or("that box is not on the print - draw it round the stamp")?;
        let mut spots = state.spots();
        let name = upsert(&mut spots, sp);
        state.set_spots(spots)?;
        switch_on(&state)?;
        Ok(SpotResult {
            settings: state.settings(),
            message: format!("Remembered \"{name}\". Scan again and it will read that exact spot first."),
        })
    })
    .await
}

/// Work out the spot from the photos you have confirmed that the reader got right.
#[tauri::command]
pub async fn learn_spots(app: AppHandle) -> Result<SpotResult, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let samples: Vec<spot::Sample> = {
            let recs = state.records.lock().map_err(|_| "busy".to_string())?;
            recs.iter()
                .filter(|r| r.status == ReviewStatus::Confirmed && matches!(r.source, DateSource::Stamp | DateSource::StampAi))
                .filter_map(|r| {
                    let a = r.analysis.as_ref()?;
                    let b = a.best.as_ref()?;
                    if b.date.is_none() || b.date != r.date || b.stamp.is_empty() {
                        return None;
                    }
                    Some(spot::Sample { print: a.print_rect, rect: b.stamp, rotation: b.rotation })
                })
                .collect()
        };
        if samples.is_empty() {
            return Err("No photo to learn from yet: confirm a few dates the reader got right (or mark the stamp, then confirm), and try again.".into());
        }
        let learned = spot::learn(&samples).ok_or("could not work out a spot from those photos")?;
        let mut spots = state.spots();
        let mut sp = learned.spot;
        sp.name = "Learned spot".to_string();
        match spots.iter().position(|s| s.name == "Learned spot") {
            Some(i) => spots[i] = sp,
            None => spots.push(sp),
        }
        state.set_spots(spots)?;
        switch_on(&state)?;
        let note = if learned.spread > 0.08 {
            format!(" They were spread over about {:.0}% of the print, so they may come from different cameras - confirm a few more from one roll.", learned.spread * 200.0)
        } else {
            String::new()
        };
        Ok(SpotResult {
            settings: state.settings(),
            message: format!("Learned the spot from {} confirmed photos.{note} Scan again to use it.", learned.used),
        })
    })
    .await
}

/// Replace the list (to switch a spot off, or delete one).
#[tauri::command]
pub fn update_spots(app: AppHandle, spots: Vec<StampSpot>) -> Result<Settings, String> {
    let state = app.state::<AppState>();
    state.set_spots(spots)?;
    Ok(state.settings())
}
