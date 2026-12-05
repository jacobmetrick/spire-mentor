//! Stamp `SRC_HASH` (see `sts2_srchash::emit_build_stamp`).

fn main() {
    sts2_srchash::emit_build_stamp("cairn-sim", "CAIRN_SIM_SRC_HASH");
}
