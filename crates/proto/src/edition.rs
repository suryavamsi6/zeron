//! Build-time routing policy. Do not remove or renumber legacy wire IDs.
use crate::HarnessId;

pub const OMP_ONLY: bool = cfg!(feature = "omp-only");
pub const UNAVAILABLE: &str = "This edition runs only Oh My Pi. Chats from other harnesses are available to read.";

pub fn permits(harness: HarnessId) -> bool {
    !OMP_ONLY || harness == HarnessId::Omp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_keeps_legacy_wire_ids_but_restricts_launch() {
        let old = serde_json::from_str::<HarnessId>(r#""claude-code""#).unwrap();
        assert_eq!(old, HarnessId::ClaudeCode);
        assert_eq!(permits(old), !OMP_ONLY);
        assert_eq!(permits(HarnessId::Mock), !OMP_ONLY);
        assert!(permits(HarnessId::Omp));
    }
}
