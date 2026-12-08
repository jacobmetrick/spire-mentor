//! The profile's first run, read from the tape header for the engine's first-run rules
//! ([`sts2_core::first_run`]).
//!
//! spgn-spec core 4.5: a replayer gives the player the recorded number of runs, E9 (header key 120) where present,
//! otherwise 0 when key 106 is set. The header row's `first_run` (Playback `TapeRows.IsFirstRun`) is key 106 or an
//! E9 entry with number of runs 0, which in single player (the only kind simulated) is the player's own. Every
//! first-run rule asks only whether the number is 0, so `first_run` is all the engine needs from E9.

use serde_json::Value;

use crate::py::{get, items, truthy};
use crate::tape::game_mode_name;

/// Every epoch the build has (`Timeline.Epochs`): 57 in v0.111.0, 66 from v0.113.0 (Blitz, Dread and the Fool's
/// seven). v0.107.1 has v0.111.0's.
#[must_use]
pub const fn build_epoch_count(version: sts2_core::GameVersion) -> u32 {
    if version as u8 >= sts2_core::GameVersion::V0_113_0 as u8 {
        66
    } else {
        57
    }
}

/// The run's number of runs, revealed epochs and whether it takes the tutorial modifications, for
/// [`sts2_core::runstate::RunState::set_profile_runs`]; `None` unless the tape is a first run.
///
/// Revealed epochs are the build's epochs less the locked ones (header key 104: every epoch not in the run's unlock
/// state). The tutorial modifications need a standard game that is not a custom one
/// (`RunManager.ShouldApplyTutorialModifications`): not a daily, Blitz or Dread run and, before v0.113, not mode
/// Custom; from v0.113 a custom run is Standard with its custom flag, which the header row lacks, so a run with
/// modifiers outside a daily counts as custom (as `save.rs` does). A first run has the custom-run epoch locked.
#[must_use]
pub fn profile_runs(h: &Value, version: sts2_core::GameVersion) -> Option<(u32, u32, bool)> {
    if !truthy(get(h, "first_run")) {
        return None;
    }
    let locked = items(get(h, "locked_epochs")).len() as u32;
    let revealed = build_epoch_count(version).saturating_sub(locked);
    let standard =
        game_mode_name(get(h, "build").as_str(), get(h, "game_mode")) == Some("standard");
    let custom = !items(get(h, "modifiers")).is_empty() && !truthy(get(h, "daily"));
    Some((0, revealed, standard && !custom))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sts2_core::GameVersion;

    fn header() -> Value {
        json!({"build": "v0.114.0", "game_mode": 1, "modifiers": [], "daily": false, "first_run": true,
               "locked_epochs": []})
    }

    #[test]
    fn not_a_first_run() {
        let mut h = header();
        h["first_run"] = json!(false);
        assert_eq!(profile_runs(&h, GameVersion::V0_114_0), None);
    }

    /// VA5WX19WNGX0's header locks all 66 v0.114 epochs: no epoch revealed.
    #[test]
    fn every_epoch_locked() {
        let mut h = header();
        let ids: Vec<String> = (0..66).map(|i| format!("E{i}_EPOCH")).collect();
        h["locked_epochs"] = json!(ids);
        assert_eq!(profile_runs(&h, GameVersion::V0_114_0), Some((0, 0, true)));
        assert_eq!(
            profile_runs(&header(), GameVersion::V0_114_0),
            Some((0, 66, true))
        );
        assert_eq!(
            profile_runs(&header(), GameVersion::V0_111_0),
            Some((0, 57, true))
        );
    }

    /// `ShouldApplyTutorialModifications`: standard and not custom.
    #[test]
    fn tutorial_modifications() {
        let mut h = header();
        h["game_mode"] = json!(2);
        assert_eq!(
            profile_runs(&h, GameVersion::V0_114_0).map(|p| p.2),
            Some(false)
        );
        let mut h = header();
        h["modifiers"] = json!(["SEALED_DECK"]);
        assert_eq!(
            profile_runs(&h, GameVersion::V0_114_0).map(|p| p.2),
            Some(false)
        );
        let mut h = header();
        h["build"] = json!("v0.111.0");
        h["game_mode"] = json!(3);
        assert_eq!(
            profile_runs(&h, GameVersion::V0_111_0).map(|p| p.2),
            Some(false)
        );
    }
}
