//! The live advisor scores a committed champion at the schema
//! `champions.toml` records for it, even with `STS2_RUNAI_PPO` set (GH #1949).
//!
//! `PolicyCache` opens `<data root>/data/ppo/<champion>` by name and never
//! follows the `STS2_RUNAI_PPO` override. It used to take the schema from
//! `features_for`, which does follow that override (to `STS2_PPO_FEATURES`),
//! so a pytest run that left the variable set handed the `SimAdvisor`
//! subprocess the Ironclad champion without `card_mods,reward_upgrade`. Its
//! shop and card-reward probabilities moved by up to 1.5 pp, and the native
//! replay tests failed only when that test ran first on the same xdist worker.
//!
//! The env var is set process-wide here, which is safe only because nextest
//! runs each test in its own process.

use std::path::{Path, PathBuf};

use sts2_advisor::policy::PolicyCache;
use sts2_core::potions::CharacterId;
use sts2_runai::ppo::features::Features;
use sts2_runai::ppo::net::{champion_features, champion_onnx_filename};

fn data_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../sts2-pycli")
}

#[test]
fn a_leaked_model_override_does_not_change_the_champions_schema() {
    let root = data_root();
    let id = CharacterId::Ironclad;
    if !root
        .join("data/ppo")
        .join(champion_onnx_filename(id))
        .is_file()
    {
        eprintln!(
            "skip: no committed Ironclad champion under {}",
            root.display()
        );
        return;
    }
    let declared = champion_features(id);
    assert_ne!(
        declared,
        Features::default(),
        "the Ironclad champion no longer declares a feature, so this test \
         cannot tell the manifest's schema from the environment's; point it \
         at a champion that does"
    );
    // What a leaking test left behind: another net, and no feature spec.
    std::env::set_var(
        "STS2_RUNAI_PPO",
        root.join("data/ppo/ppo_fullrun_it350.onnx"),
    );
    std::env::remove_var("STS2_PPO_FEATURES");
    assert_eq!(Features::active(), Features::default());

    let net = PolicyCache::new(root)
        .get("Ironclad")
        .0
        .expect("the Ironclad champion loads");
    assert_eq!(
        net.features, declared,
        "the advisor loaded the committed champion but took its encoder \
         schema from STS2_RUNAI_PPO's lane: the net is scored on observations \
         it never trained on"
    );
}
