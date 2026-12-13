//! Hides blocked users completely: when enabled, the client never renders a
//! blocked user — not in member lists, DM lists, voice channels or chat
//! messages — until they are unblocked. The app consults this plugin's enabled
//! state at those render sites (like MemberCount and BetterFolders); the rule
//! itself is the relationship kind (`2` = blocked).

use crate::{Plugin, PluginMeta};

pub struct NoBlockedUsers;

impl Plugin for NoBlockedUsers {
    fn meta(&self) -> PluginMeta {
        PluginMeta::builtin(
            "NoBlockedUsers",
            "No Blocked Users",
            "Makes users you've blocked vanish: hidden from member lists, DM lists, voice channels and chat messages.",
            &["RustCord"],
            None,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let meta = NoBlockedUsers.meta();
        assert_eq!(meta.id, "NoBlockedUsers");
        assert!(!meta.default_enabled);
        assert!(NoBlockedUsers.settings().is_empty());
    }
}
